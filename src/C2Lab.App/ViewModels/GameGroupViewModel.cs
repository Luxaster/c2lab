using CommunityToolkit.Mvvm.ComponentModel;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Windows.Foundation;
using Windows.UI;

namespace c2Lab.App.ViewModels;

/// <summary>磁贴的三种大小：大 2×2、中 1×2（竖长）、小 1×1。</summary>
public enum GameTileSize
{
    Large,
    Medium,
    Small,
}

/// <summary>
/// 一款游戏在界面上的一条记录：游戏面板里一块可选大小的图标框。
/// 区服切换不再贴在磁贴上，而是走标题栏那个切换按钮（见 <see cref="MainViewModel.RegionSwitchLabel"/>）。
/// </summary>
public sealed partial class GameGroupViewModel : ObservableObject
{
    /// <summary>
    /// 列数换算基准边长（DIP）：真实格边长由面板宽度 / 列数算出。
    /// 取 84 是为了让「3 个小图标（含缝）拼起来 = 一块大图标（2 格）」，实测 12 列 / 约 86。
    /// </summary>
    public const double CellSize = 84;

    private readonly List<TileViewModel> _regions = new();

    public GameGroupViewModel(string game, IReadOnlyList<TileViewModel> regions)
    {
        Game = game;
        _regions.AddRange(regions);
        ActiveTile = regions.Count > 0 ? regions[0] : throw new ArgumentException("分组至少一个区服", nameof(regions));
        foreach (var tile in _regions)
        {
            tile.PropertyChanged += (_, args) =>
            {
                // 下载进度每秒会更新多次，只有这些字段才影响磁贴外观
                if (args.PropertyName is nameof(TileViewModel.Installed)
                    or nameof(TileViewModel.Running)
                    or nameof(TileViewModel.IsInstalling)
                    or nameof(TileViewModel.Conflict)
                    or nameof(TileViewModel.Logo)
                    or nameof(TileViewModel.Icon)
                    or nameof(TileViewModel.UpdateAvailable))
                {
                    RefreshDerived();
                }
            };
        }

        _accentHex = regions[0].AccentHex;
        RefreshDerived();
    }

    private string _accentHex;

    public string Game { get; }

    public IReadOnlyList<TileViewModel> Regions => _regions;

    /// <summary>当前停留的区服。由标题栏的切换按钮改这个值。</summary>
    [ObservableProperty]
    public partial TileViewModel ActiveTile { get; set; }

    partial void OnActiveTileChanged(TileViewModel value)
    {
        OnPropertyChanged(nameof(Name));
        OnPropertyChanged(nameof(HasUpdate));
        OnPropertyChanged(nameof(Icon));
        OnPropertyChanged(nameof(IconVisibility));
        OnPropertyChanged(nameof(TileVisibility));
        OnPropertyChanged(nameof(SyncSupported));
        OnPropertyChanged(nameof(AccentBrush));
    }

    /// <summary>同一游戏的另一个区服；只有一个区服时为 null。</summary>
    public TileViewModel? Other => _regions.FirstOrDefault(tile => tile != ActiveTile);

    public string Name => ActiveTile.Name;

    /// <summary>磁贴上的官方方形图标（当前区服）。</summary>
    public BitmapImage? Icon => ActiveTile.Icon;

    public Visibility IconVisibility => Icon is null ? Visibility.Collapsed : Visibility.Visible;

    /// <summary>能不能走官方同步（只有米哈游）。外部厂商条目没有素材时用文字标题占位。</summary>
    public bool SyncSupported => ActiveTile.SyncSupported;

    /// <summary>磁贴本身是否出现：有图标就正常显示；没有图标但本来就不走官方同步的，用文字占位显示。</summary>
    public Visibility TileVisibility =>
        Icon is not null || !SyncSupported ? Visibility.Visible : Visibility.Collapsed;

    /// <summary>没有官方图标时退回主色渐变块，保证磁贴永远有东西可看。</summary>
    public Brush TileBackground
    {
        get
        {
            var baseColor = TileViewModel.ParseColor(_accentHex);
            var deep = Color.FromArgb(
                255,
                (byte)(baseColor.R * 0.62),
                (byte)(baseColor.G * 0.62),
                (byte)(baseColor.B * 0.62));
            return new LinearGradientBrush
            {
                StartPoint = new Point(0, 0),
                EndPoint = new Point(0.85, 1),
                GradientStops =
                {
                    new GradientStop { Color = baseColor, Offset = 0 },
                    new GradientStop { Color = deep, Offset = 1 },
                },
            };
        }
    }

    public Brush AccentBrush => ActiveTile.AccentBrush;

    /// <summary>官方字标：跟随界面语言，中文界面下国际服也用中文 LOGO。</summary>
    public BitmapImage? Logo
    {
        get
        {
            foreach (var tile in _regions)
            {
                if (tile.Logo is not null)
                {
                    return tile.Logo;
                }
            }
            return null;
        }
    }

    public Visibility LogoVisibility => Logo is null ? Visibility.Collapsed : Visibility.Visible;

    /// <summary>既没有图标也没有字标时，才退回文字标题。</summary>
    public Visibility TextTitleVisibility =>
        Logo is null && Icon is null ? Visibility.Visible : Visibility.Collapsed;

    /// <summary>当前这条轨道是否就是中间大图展示的那款游戏。</summary>
    [ObservableProperty]
    public partial bool IsActive { get; set; }

    partial void OnIsActiveChanged(bool value) => OnPropertyChanged(nameof(SelectionVisibility));

    public Visibility SelectionVisibility => IsActive ? Visibility.Visible : Visibility.Collapsed;

    public double ProgressValue => _regions.Max(tile => tile.Progress);

    public Visibility ProgressVisibility => AnyInstalling ? Visibility.Visible : Visibility.Collapsed;

    /// <summary>图标底部的状态：运行中 > 安装百分比；有新版只亮红点，不写字。</summary>
    public string BadgeText
    {
        get
        {
            if (AnyRunning)
            {
                return "运行中";
            }
            if (AnyInstalling)
            {
                return $"{ProgressValue:0}%";
            }
            return string.Empty;
        }
    }

    public Visibility BadgeVisibility =>
        string.IsNullOrEmpty(BadgeText) ? Visibility.Collapsed : Visibility.Visible;

    /// <summary>这块框里有任意一服可以升级时的红点。</summary>
    public Visibility UpdateDotVisibility =>
        HasUpdate && !AnyInstalling && !AnyRunning ? Visibility.Visible : Visibility.Collapsed;

    /// <summary>游戏框的大小。默认全部小图标（1×1），可单独换。</summary>
    [ObservableProperty]
    public partial GameTileSize TileSize { get; set; } = GameTileSize.Small;

    partial void OnTileSizeChanged(GameTileSize value)
    {
        OnPropertyChanged(nameof(TileColumnSpan));
        OnPropertyChanged(nameof(TileRowSpan));
        OnPropertyChanged(nameof(IconBoxSize));
        OnPropertyChanged(nameof(SizeLabel));
    }

    /// <summary>跨列数：大 2 格、中 1 格、小 1 格。</summary>
    public int TileColumnSpan => TileSize == GameTileSize.Large ? 2 : 1;

    /// <summary>跨行数：大 2 格、中 2 格（竖长）、小 1 格。</summary>
    public int TileRowSpan => TileSize == GameTileSize.Small ? 1 : 2;

    /// <summary>图标在这块磁贴里最多能占的边长：小参数由面板真实格边长算，见 MainWindow。</summary>
    public double IconBoxSize => TileSize switch
    {
        GameTileSize.Large => 160,
        GameTileSize.Medium => 76,
        _ => 76,
    };

    public string SizeLabel => TileSize switch
    {
        GameTileSize.Large => "大图标",
        GameTileSize.Medium => "中图标",
        _ => "小图标",
    };

    /// <summary>图标区里这块框所在的列（格坐标，拖动摆放后落在这里）。</summary>
    [ObservableProperty]
    public partial int SlotColumn { get; set; }

    /// <summary>图标区里这块框所在的行（格坐标）。</summary>
    [ObservableProperty]
    public partial int SlotRow { get; set; }

    public bool HasUpdate => _regions.Any(tile => tile.Installed && tile.UpdateAvailable);

    private void RefreshDerived()
    {
        InstalledCount = _regions.Count(t => t.Installed);
        AnyRunning = _regions.Any(t => t.Running);
        AnyInstalling = _regions.Any(t => t.IsInstalling);
        OnPropertyChanged(nameof(Name));
        OnPropertyChanged(nameof(Logo));
        OnPropertyChanged(nameof(LogoVisibility));
        OnPropertyChanged(nameof(HasUpdate));
        OnPropertyChanged(nameof(BadgeText));
        OnPropertyChanged(nameof(BadgeVisibility));
        OnPropertyChanged(nameof(UpdateDotVisibility));
        OnPropertyChanged(nameof(ProgressValue));
        OnPropertyChanged(nameof(ProgressVisibility));
        OnPropertyChanged(nameof(Icon));
        OnPropertyChanged(nameof(IconVisibility));
        OnPropertyChanged(nameof(TileVisibility));
        OnPropertyChanged(nameof(SyncSupported));
        OnPropertyChanged(nameof(TextTitleVisibility));
    }

    [ObservableProperty]
    public partial int InstalledCount { get; set; }

    [ObservableProperty]
    public partial bool AnyRunning { get; set; }

    [ObservableProperty]
    public partial bool AnyInstalling { get; set; }

    /// <summary>换到另一个区服；只有一个区服时返回 null。</summary>
    public TileViewModel? NextRegion()
    {
        if (_regions.Count < 2)
        {
            return null;
        }
        return _regions.First(tile => tile != ActiveTile);
    }
}
