using System.Globalization;
using CommunityToolkit.Mvvm.ComponentModel;
using c2Lab.App.Models;
using Microsoft.UI;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Windows.Foundation;
using Windows.UI;

namespace c2Lab.App.ViewModels;

/// <summary>
/// 一个磁贴 = 一个 (游戏 × 区服)。所有展示文案都在这里派生，页面只负责摆位置。
/// </summary>
public sealed class TileViewModel : ObservableObject
{
    public TileViewModel(TileDto dto)
    {
        Apply(dto);
    }

    private string _key = string.Empty;
    private string _name = string.Empty;
    private string _nameEn = string.Empty;
    private string _regionLabel = string.Empty;
    private string _game = string.Empty;
    private string _accentHex = "#4C8FD1";
    private bool _installed;
    private string? _installPath;
    private string? _localVersion;
    private string? _latestVersion;
    private string? _downloadVersion;
    private long _packageSize;
    private bool _updateAvailable;
    private bool _updateApplicable;
    private bool _running;
    private string? _error;
    private string? _conflict;
    private bool _isSelected;
    private double _progress;
    private bool _isInstalling;
    private string _phaseText = string.Empty;
    private string _speedText = string.Empty;
    private Brush? _accentBrush;
    private Brush? _headerBrush;
    private BitmapImage? _logo;
    private BitmapImage? _hero;
    private BitmapImage? _icon;

    /// <summary>官方方形游戏图标（`getGames` 的 `display.icon`），游戏框用它居中显示。</summary>
    public BitmapImage? Icon
    {
        get => _icon;
        set
        {
            if (SetProperty(ref _icon, value))
            {
                OnPropertyChanged(nameof(HasIcon));
            }
        }
    }

    public bool HasIcon => _icon is not null;

    /// <summary>官方字标。按系统语言同步，中文界面下两个区服都用中文 LOGO。</summary>
    public BitmapImage? Logo
    {
        get => _logo;
        set => SetProperty(ref _logo, value);
    }

    /// <summary>官方版本大图（该区服自己的那张），中间主视觉用它铺满。</summary>
    public BitmapImage? Hero
    {
        get => _hero;
        set
        {
            if (SetProperty(ref _hero, value))
            {
                OnPropertyChanged(nameof(HasHero));
            }
        }
    }

    public bool HasHero => _hero is not null;

    public string Key
    {
        get => _key;
        private set => SetProperty(ref _key, value);
    }

    public string Name
    {
        get => _name;
        private set => SetProperty(ref _name, value);
    }

    public string NameEn
    {
        get => _nameEn;
        private set => SetProperty(ref _nameEn, value);
    }

    public string RegionLabel
    {
        get => _regionLabel;
        private set => SetProperty(ref _regionLabel, value);
    }

    public string Game
    {
        get => _game;
        private set => SetProperty(ref _game, value);
    }

    public bool Installed
    {
        get => _installed;
        private set
        {
            if (SetProperty(ref _installed, value))
            {
                RaiseDerived();
            }
        }
    }

    public string? InstallPath
    {
        get => _installPath;
        private set
        {
            if (SetProperty(ref _installPath, value))
            {
                OnPropertyChanged(nameof(InstallPathText));
            }
        }
    }

    public string? LocalVersion
    {
        get => _localVersion;
        private set
        {
            if (SetProperty(ref _localVersion, value))
            {
                RaiseDerived();
            }
        }
    }

    public string? LatestVersion
    {
        get => _latestVersion;
        private set
        {
            if (SetProperty(ref _latestVersion, value))
            {
                RaiseDerived();
            }
        }
    }

    /// <summary>我们手上能真正下到的全量包版本（官方 major 包），常落后于 <see cref="LatestVersion"/>。</summary>
    public string? DownloadVersion
    {
        get => _downloadVersion;
        private set
        {
            if (SetProperty(ref _downloadVersion, value))
            {
                OnPropertyChanged(nameof(PackageGapText));
                OnPropertyChanged(nameof(PackageGapVisibility));
                OnPropertyChanged(nameof(SizeVisibility));
            }
        }
    }

    /// <summary>只在「我们能下的包确实比本地新、但不是官方最新」时说明差距，别让人以为点了就能升到最新。</summary>
    public string PackageGapText =>
        DownloadVersion is null
        || LatestVersion is null
        || DownloadVersion == LatestVersion
        || !IsNewerThanLocal(DownloadVersion)
            ? string.Empty
            : $"可下载 {DownloadVersion}，最新 {LatestVersion}";

    public Visibility PackageGapVisibility =>
        string.IsNullOrEmpty(PackageGapText) ? Visibility.Collapsed : Visibility.Visible;

    /// <summary>体积是「可下载那份包」的，只有未安装或那份包比本地新时才有意义。</summary>
    public Visibility SizeVisibility =>
        !Installed || IsNewerThanLocal(DownloadVersion) ? Visibility.Visible : Visibility.Collapsed;

    /// <summary>分段比较点分版本号；解析不了的按「不比本地新」处理，宁可少显示。</summary>
    private bool IsNewerThanLocal(string? candidate)
    {
        if (candidate is null || LocalVersion is null)
        {
            return false;
        }

        var left = candidate.Split('.');
        var right = LocalVersion.Split('.');
        var length = Math.Max(left.Length, right.Length);
        for (var i = 0; i < length; i++)
        {
            var a = i < left.Length && int.TryParse(left[i], out var parsedA) ? parsedA : 0;
            var b = i < right.Length && int.TryParse(right[i], out var parsedB) ? parsedB : 0;
            if (a != b)
            {
                return a > b;
            }
        }

        return false;
    }

    public long PackageSize
    {
        get => _packageSize;
        private set
        {
            if (SetProperty(ref _packageSize, value))
            {
                OnPropertyChanged(nameof(SizeText));
            }
        }
    }

    /// <summary>官方有比本地更新的版本：红点看这个。</summary>
    public bool UpdateAvailable
    {
        get => _updateAvailable;
        private set
        {
            if (SetProperty(ref _updateAvailable, value))
            {
                RaiseDerived();
            }
        }
    }

    /// <summary>这次新版我们真的能装到（手上全量包就是最新）；false 时只提示差距，不给下载入口。</summary>
    public bool UpdateApplicable
    {
        get => _updateApplicable;
        private set
        {
            if (SetProperty(ref _updateApplicable, value))
            {
                RaiseDerived();
            }
        }
    }

    public bool Running
    {
        get => _running;
        private set
        {
            if (SetProperty(ref _running, value))
            {
                RaiseDerived();
            }
        }
    }

    public string? Error
    {
        get => _error;
        private set
        {
            if (SetProperty(ref _error, value))
            {
                OnPropertyChanged(nameof(HasError));
                OnPropertyChanged(nameof(ErrorText));
            }
        }
    }

    /// <summary>目录同时可能是另一个区服时，对方的名字；非空表示归属待确认。</summary>
    public string? Conflict
    {
        get => _conflict;
        private set
        {
            if (SetProperty(ref _conflict, value))
            {
                OnPropertyChanged(nameof(HasConflict));
                OnPropertyChanged(nameof(ConflictText));
                RaiseDerived();
            }
        }
    }

    public bool HasConflict => !string.IsNullOrEmpty(Conflict);

    public string ConflictText => HasConflict
        ? $"这个目录也能被「{Conflict}」使用。先点「指定目录」选定它属于哪个区服，再启动或安装。"
        : string.Empty;

    public bool IsSelected
    {        get => _isSelected;
        set
        {
            if (SetProperty(ref _isSelected, value))
            {
                OnPropertyChanged(nameof(OutlineBrush));
                OnPropertyChanged(nameof(OutlineThickness));
            }
        }
    }

    public string AccentHex => _accentHex;

    public double Progress
    {
        get => _progress;
        private set => SetProperty(ref _progress, value);
    }

    public bool IsInstalling
    {
        get => _isInstalling;
        private set
        {
            if (SetProperty(ref _isInstalling, value))
            {
                RaiseDerived();
            }
        }
    }

    public string PhaseText
    {
        get => _phaseText;
        private set => SetProperty(ref _phaseText, value);
    }

    public string SpeedText
    {
        get => _speedText;
        private set
        {
            if (SetProperty(ref _speedText, value))
            {
                OnPropertyChanged(nameof(ProgressText));
            }
        }
    }

    public Brush AccentBrush => _accentBrush ??= new SolidColorBrush(ParseColor(_accentHex));

    /// <summary>详情页头部底板：主色到更深的同色，保证白色字标始终有对比。</summary>
    public Brush HeaderBrush => _headerBrush ??= CreateHeaderBrush();

    public Brush OutlineBrush => IsSelected ? AccentBrush : new SolidColorBrush(Colors.Transparent);

    public Thickness OutlineThickness => new(IsSelected ? 2 : 1);

    public Visibility ProgressVisibility => IsInstalling ? Visibility.Visible : Visibility.Collapsed;

    /// <summary>有新版可用时的红点：只用一个小方块，不写字。</summary>
    public Visibility UpdateDotVisibility =>
        UpdateAvailable && !IsInstalling ? Visibility.Visible : Visibility.Collapsed;

    public Visibility RunningVisibility => Running ? Visibility.Visible : Visibility.Collapsed;

    public string VersionText
    {
        get
        {
            if (!Installed)
            {
                return LatestVersion is null ? "未安装" : $"未安装 · 最新 {LatestVersion}";
            }
            if (UpdateAvailable && LatestVersion is not null)
            {
                return $"{LocalVersion ?? "版本未知"} → {LatestVersion}";
            }
            return LocalVersion ?? "版本未知";
        }
    }

    public string StatusText
    {
        get
        {
            if (HasConflict)
            {
                return "区服待确认";
            }
            if (Error is { Length: > 0 })
            {
                return Error;
            }
            if (IsInstalling)
            {
                return string.IsNullOrEmpty(PhaseText) ? "处理中…" : PhaseText;
            }
            if (Running)
            {
                return "运行中";
            }
            if (!Installed)
            {
                return "未安装";
            }
            // 有新版时不写字：磁贴角落一个红点就够；我们手上没有那份包，就直接说他该去哪儿
            return UpdateAvailable && !UpdateApplicable
                ? $"请用官方启动器升到 {LatestVersion}"
                : "已安装";
        }
    }

    public string ProgressText
    {
        get
        {
            if (!IsInstalling)
            {
                return string.Empty;
            }
            return string.IsNullOrEmpty(SpeedText) ? $"{Progress:0}%" : $"{Progress:0}% · {SpeedText}";
        }
    }

    /// <summary>
    /// 能不能走官方同步：只有米哈游条目为 true。false 时版本/下载都不在内建能力里，
    /// 主按钮只负责「启动」，未安装时提示去官方启动器。
    /// </summary>
    public bool SyncSupported { get; private set; } = true;

    /// <summary>本启动器能不能装/更新这个条目：false 时主按钮只提示去官方启动器。</summary>
    public bool DownloadSupported { get; private set; } = true;

    /// <summary>主按钮只承担「启动 / 安装 / 取消 / 运行中」，更新交给旁边的圆形小按钮。</summary>
    public string ActionText
    {
        get
        {
            if (IsInstalling)
            {
                return "取消";
            }
            if (Running)
            {
                return "运行中";
            }
            if (Installed)
            {
                // 有能装的新版本就直接把主按钮变成「更新」，不再单留一个突兀的圆形按钮
                return CanQuickUpdate ? "更新" : "启动";
            }
            return DownloadSupported ? "安装" : "用官方启动器";
        }
    }

    public bool CanInstall => !IsInstalling && !HasConflict;

    /// <summary>
    /// 主操作按钮：下载中它变成「取消」，必须可点；运行中禁用；区服待确认时禁用。
    /// 其余状态（安装 / 启动）都可点。
    /// </summary>
    public bool CanPrimary =>
        IsInstalling || (!Running && !HasConflict && (DownloadSupported || Installed));

    /// <summary>能真的装上这个新版、且当前没在下载/运行时，才出现方形快捷按钮。</summary>
    public bool CanQuickUpdate => Installed && UpdateApplicable && !IsInstalling && !Running && !HasConflict;

    public Visibility QuickUpdateVisibility => CanQuickUpdate ? Visibility.Visible : Visibility.Collapsed;

    public string QuickUpdateHint => LatestVersion is null ? "安装最新版本" : $"安装最新版本 {LatestVersion}";

    public bool HasError => !string.IsNullOrEmpty(Error);

    public string ErrorText => Error ?? string.Empty;

    public string InstallPathText => InstallPath ?? "未安装";

    public string SizeText => PackageSize <= 0
        ? "—"
        : $"{PackageSize / 1024d / 1024d / 1024d:0.0} GB";

    public void Apply(TileDto dto)
    {
        Key = dto.Key;
        Name = dto.Name;
        NameEn = dto.NameEn;
        RegionLabel = dto.RegionLabel;
        Game = dto.Game;
        _accentHex = dto.Accent;
        _accentBrush = null;
        _headerBrush = null;
        Installed = dto.Installed;
        InstallPath = dto.InstallPath;
        LocalVersion = dto.LocalVersion;
        LatestVersion = dto.LatestVersion;
        DownloadVersion = dto.DownloadVersion;
        PackageSize = dto.PackageSize;
        UpdateAvailable = dto.UpdateAvailable;
        UpdateApplicable = dto.UpdateApplicable;
        Running = dto.Running;
        SyncSupported = dto.SyncSupported;
        DownloadSupported = dto.DownloadSupported;
        Error = dto.Error;
        Conflict = dto.Conflict;

        OnPropertyChanged(nameof(AccentBrush));
        OnPropertyChanged(nameof(HeaderBrush));
        RaiseDerived();
    }

    public void BeginInstall(long taskId, string version)
    {
        IsInstalling = true;
        Progress = 0;
        PhaseText = $"准备安装 {version}";
        SpeedText = string.Empty;
        Error = null;
        RaiseDerived();
    }

    public void ApplyDownload(TaskProgress progress)
    {
        IsInstalling = true;
        Progress = progress.Total > 0 ? progress.Done * 100d / progress.Total : 0;
        PhaseText = "正在下载";
        SpeedText = progress.Speed > 0 ? $"{FormatSpeed(progress.Speed)}/s" : string.Empty;
        RaiseDerived();
    }

    public void ApplyExtract(TaskProgress progress)
    {
        IsInstalling = true;
        Progress = progress.Total > 0 ? progress.Done * 100d / progress.Total : 0;
        PhaseText = "正在解包";
        SpeedText = string.Empty;
        RaiseDerived();
    }

    public void MarkRunning(bool running) => Running = running;

    /// <summary>核心侧已经没有这个任务（完成 / 取消 / 失败）：收起进度与「取消」态。</summary>
    public void EndTask()
    {
        if (!IsInstalling && Progress == 0 && string.IsNullOrEmpty(PhaseText))
        {
            return;
        }
        IsInstalling = false;
        Progress = 0;
        PhaseText = string.Empty;
        SpeedText = string.Empty;
        RaiseDerived();
    }

    /// <summary>核心侧仍有任务在跑（例如界面重开过）：把进度恢复出来。</summary>
    public void ResumeTask(TaskSummaryDto summary)
    {
        IsInstalling = true;
        Progress = summary.Total > 0 ? summary.Done * 100d / summary.Total : 0;
        PhaseText = summary.Phase switch
        {
            "extracting" => "正在解包",
            "downloading" => "正在下载",
            _ => "准备下载",
        };
        RaiseDerived();
    }

    public void FinishInstall(string message)
    {
        IsInstalling = false;
        Progress = 0;
        PhaseText = string.Empty;
        SpeedText = string.Empty;
        if (!string.IsNullOrEmpty(message))
        {
            Error = message;
        }
        RaiseDerived();
    }

    private void RaiseDerived()
    {
        OnPropertyChanged(nameof(StatusText));
        OnPropertyChanged(nameof(VersionText));
        OnPropertyChanged(nameof(ActionText));
        OnPropertyChanged(nameof(CanInstall));
        OnPropertyChanged(nameof(CanPrimary));
        OnPropertyChanged(nameof(CanQuickUpdate));
        OnPropertyChanged(nameof(QuickUpdateVisibility));
        OnPropertyChanged(nameof(QuickUpdateHint));
        OnPropertyChanged(nameof(ProgressVisibility));
        OnPropertyChanged(nameof(ProgressText));
        OnPropertyChanged(nameof(UpdateDotVisibility));
        OnPropertyChanged(nameof(SizeVisibility));
        OnPropertyChanged(nameof(PackageGapText));
        OnPropertyChanged(nameof(PackageGapVisibility));
    }

    /// <summary>主色压暗 35% 作为渐变终点：白色官方字标在任何主色上都压得住。</summary>
    private Brush CreateHeaderBrush()
    {
        var baseColor = ParseColor(_accentHex);
        var deep = Color.FromArgb(
            255,
            (byte)(baseColor.R * 0.62),
            (byte)(baseColor.G * 0.62),
            (byte)(baseColor.B * 0.62));
        return new LinearGradientBrush
        {
            StartPoint = new Point(0, 0),
            EndPoint = new Point(1, 1),
            GradientStops =
            {
                new GradientStop { Color = baseColor, Offset = 0 },
                new GradientStop { Color = deep, Offset = 1 },
            },
        };
    }

    private static string FormatSpeed(long bytesPerSecond) => bytesPerSecond switch
    {
        > 1024 * 1024 => $"{bytesPerSecond / 1024d / 1024d:0.0} MB",
        > 1024 => $"{bytesPerSecond / 1024d:0.0} KB",
        _ => $"{bytesPerSecond} B",
    };

    internal static Color ParseColor(string hex)
    {
        if (hex.Length == 7 && hex[0] == '#'
            && byte.TryParse(hex.AsSpan(1, 2), NumberStyles.HexNumber, CultureInfo.InvariantCulture, out var r)
            && byte.TryParse(hex.AsSpan(3, 2), NumberStyles.HexNumber, CultureInfo.InvariantCulture, out var g)
            && byte.TryParse(hex.AsSpan(5, 2), NumberStyles.HexNumber, CultureInfo.InvariantCulture, out var b))
        {
            return Color.FromArgb(255, r, g, b);
        }
        return Colors.Gray;
    }
}
