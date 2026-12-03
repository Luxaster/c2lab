using System.Collections.ObjectModel;
using System.Text.Json;
using CommunityToolkit.Mvvm.ComponentModel;
using c2Lab.App.Models;
using c2Lab.App.Services;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;

namespace c2Lab.App.ViewModels;

/// <summary>主界面的状态与命令。视图只做渲染，不做业务判断。</summary>
public sealed partial class MainViewModel : ObservableObject
{
    private bool _watching;

    private readonly UiStateStore _uiState = new();

    /// <summary>按区服键缓存官方字标，同一张图给同游戏的两个区服共用。</summary>
    private readonly Dictionary<string, BitmapImage> _logos = new();

    /// <summary>按区服键缓存版本大图，中间主视觉用它。</summary>
    private readonly Dictionary<string, BitmapImage> _heroes = new();

    /// <summary>按区服键缓存官方方形图标，游戏框用它。</summary>
    private readonly Dictionary<string, BitmapImage> _icons = new();

    /// <summary>游戏 → (国服键, 国际服键)。用来按界面语言挑一张字标。</summary>
    private static readonly Dictionary<string, (string Cn, string Global)> LogoKeys = new()
    {
        ["genshin"] = ("hk4e_cn", "hk4e_global"),
        ["starRail"] = ("hkrpg_cn", "hkrpg_global"),
        ["zzz"] = ("nap_cn", "nap_global"),
        ["hi3"] = ("bh3_cn", "bh3_global"),
        ["petitPlanet"] = ("hyg_cn", "hyg_global"),
    };

    public MainViewModel()
    {
        CoreClient.Progress += OnProgress;
        StatusText = "正在连接核心…";
        InstallRoot = string.Empty;
        CoreVersion = string.Empty;
        Language = "zh-cn";
        Concurrency = 4;
        DownloadLimitKbps = 0;
        HeroName = string.Empty;
        HeroRegion = string.Empty;
        HeroFallbackBrush = new SolidColorBrush(Microsoft.UI.Colors.Black);
        RailAccentBrush = new SolidColorBrush(Microsoft.UI.Colors.Black);
        Content.PropertyChanged += (_, args) =>
        {
            if (args.PropertyName is nameof(ContentViewModel.HasBanners)
                or nameof(ContentViewModel.SelectedBannerIndex))
            {
                OnPropertyChanged(nameof(CurrentBanner));
                OnPropertyChanged(nameof(BannerVisibility));
                OnPropertyChanged(nameof(ActivityBoxVisibility));
                OnPropertyChanged(nameof(BannerIndexText));
                OnPropertyChanged(nameof(BannerNavVisibility));
            }
        };
        // 轮播图是异步加进来的：第一张到的时候也要把计数和按钮刷出来
        Content.Banners.CollectionChanged += (_, _) =>
        {
            OnPropertyChanged(nameof(CurrentBanner));
            OnPropertyChanged(nameof(BannerVisibility));
            OnPropertyChanged(nameof(ActivityBoxVisibility));
            OnPropertyChanged(nameof(BannerIndexText));
            OnPropertyChanged(nameof(BannerNavVisibility));
        };
    }

    public ObservableCollection<TileViewModel> Tiles { get; } = new();

    /// <summary>游戏框：一款游戏一条，Tiles 仍是区服状态的唯一数据源。</summary>
    public ObservableCollection<GameGroupViewModel> Groups { get; } = new();

    public ContentViewModel Content { get; } = new();

    [ObservableProperty]
    public partial TileViewModel? SelectedTile { get; set; }

    /// <summary>中间大图：跟着当前选中区服走，区服一换图就换。</summary>
    [ObservableProperty]
    public partial BitmapImage? Hero { get; set; }

    /// <summary>大图没下载完/解码失败时的底色。</summary>
    [ObservableProperty]
    public partial Brush HeroFallbackBrush { get; set; }

    [ObservableProperty]
    public partial string HeroName { get; set; }

    [ObservableProperty]
    public partial string HeroRegion { get; set; }

    /// <summary>信息栏头部主色竖条的颜色：跟着当前游戏的主色走。</summary>
    [ObservableProperty]
    public partial Brush RailAccentBrush { get; set; }

    /// <summary>游戏面板里那块「小图活动框」用的图：当前区服轮播的第一张。</summary>
    public BitmapImage? CurrentBanner
    {
        get
        {
            var banners = Content.Banners;
            if (banners.Count == 0)
            {
                return null;
            }
            var index = Math.Clamp(Content.SelectedBannerIndex, 0, banners.Count - 1);
            return banners[index].Image;
        }
    }

    /// <summary>小图活动框右下角的「当前 / 总数」。</summary>
    public string BannerIndexText =>
        Content.Banners.Count == 0
            ? string.Empty
            : $"{Math.Clamp(Content.SelectedBannerIndex, 0, Content.Banners.Count - 1) + 1} / {Content.Banners.Count}";

    public Visibility BannerVisibility => CurrentBanner is null ? Visibility.Collapsed : Visibility.Visible;

    /// <summary>活动框整块是否出现：图还没到位时先藏起来，不留一块空壳。</summary>
    public Visibility ActivityBoxVisibility => CurrentBanner is null ? Visibility.Collapsed : Visibility.Visible;

    /// <summary>大图是否出现：图没到位时先不画，避免闪一块底色。</summary>
    public Visibility HeroVisibility => Hero is null ? Visibility.Collapsed : Visibility.Visible;

    /// <summary>轮播框上的左右按钮是否该出现：只有一张或没有就不翻。</summary>
    public Visibility BannerNavVisibility => Content.Banners.Count > 1 ? Visibility.Visible : Visibility.Collapsed;

    /// <summary>点活动框：在默认浏览器里打开这张活动图对应的页面。</summary>
    public void OpenCurrentBanner()
    {
        var banners = Content.Banners;
        if (banners.Count == 0)
        {
            return;
        }
        var index = Math.Clamp(Content.SelectedBannerIndex, 0, banners.Count - 1);
        banners[index].OpenCommand.Execute(null);
    }

    /// <summary>标题栏按钮：当前选中的那款游戏。</summary>
    public GameGroupViewModel? CurrentGroup =>
        Groups.FirstOrDefault(group => SelectedTile is not null && group.Game == SelectedTile.Game);

    /// <summary>标题栏切换按钮上写的字：写的是「点了会切到哪一服」。</summary>
    public string RegionSwitchLabel =>
        CurrentGroup?.Other is { } other ? $"切到{other.RegionLabel}" : "单一区服";

    public string RegionSwitchToolTip => CurrentGroup?.Other is { } other
        ? $"当前 {CurrentGroup?.ActiveTile.RegionLabel}，点击切到{other.RegionLabel}"
        : "这款游戏只有一个区服";

    public Visibility RegionSwitchVisibility =>
        CurrentGroup?.Other is null ? Visibility.Collapsed : Visibility.Visible;

    [ObservableProperty]
    public partial bool IsRefreshing { get; set; }

    [ObservableProperty]
    public partial string StatusText { get; set; }

    [ObservableProperty]
    public partial string InstallRoot { get; set; }

    [ObservableProperty]
    public partial string CoreVersion { get; set; }

    [ObservableProperty]
    public partial int Concurrency { get; set; }

    /// <summary>下载限速（KB/s）；0 = 不限速。</summary>
    [ObservableProperty]
    public partial int DownloadLimitKbps { get; set; }

    /// <summary>实际使用的接口语言（跟系统语言走），中文环境为 zh-cn。</summary>
    [ObservableProperty]
    public partial string Language { get; set; }

    private bool IsChinese => Language.StartsWith("zh", StringComparison.OrdinalIgnoreCase);

    /// <summary>状态栏用：让用户能直接看出当前取的是哪套官方语言素材。</summary>
    public string LanguageLabel => Language switch
    {
        "zh-cn" => "简体中文",
        "zh-tw" => "繁體中文",
        "en-us" => "English",
        "ja-jp" => "日本語",
        "ko-kr" => "한국어",
        _ => Language,
    };

    partial void OnLanguageChanged(string value) => OnPropertyChanged(nameof(LanguageLabel));

    private TileViewModel? _heroTile;

    partial void OnSelectedTileChanged(TileViewModel? oldValue, TileViewModel? newValue)
    {
        if (oldValue is not null)
        {
            oldValue.IsSelected = false;
            oldValue.PropertyChanged -= OnHeroTileChanged;
        }
        if (newValue is null)
        {
            _heroTile = null;
            return;
        }

        newValue.IsSelected = true;
        foreach (var group in Groups)
        {
            var active = group.Game == newValue.Game;
            group.IsActive = active;
            if (active)
            {
                group.ActiveTile = newValue;
            }
        }
        _uiState.Remember(newValue.Game, newValue.Key);
        _heroTile = newValue;
        newValue.PropertyChanged += OnHeroTileChanged;
        ApplyHero(newValue);
        OnPropertyChanged(nameof(CurrentGroup));
        OnPropertyChanged(nameof(RegionSwitchLabel));
        OnPropertyChanged(nameof(RegionSwitchToolTip));
        OnPropertyChanged(nameof(RegionSwitchVisibility));
        _ = LoadContentAsync(newValue.Key);
    }

    /// <summary>版本、进度、图片都有可能后到：当前选中条目的这些字段一变，信息带就跟着刷。</summary>
    private void OnHeroTileChanged(object? sender, System.ComponentModel.PropertyChangedEventArgs e)
    {
        if (e.PropertyName is nameof(TileViewModel.Installed)
            or nameof(TileViewModel.UpdateAvailable)
            or nameof(TileViewModel.LocalVersion)
            or nameof(TileViewModel.LatestVersion)
            or nameof(TileViewModel.PackageSize)
            or nameof(TileViewModel.InstallPath)
            or nameof(TileViewModel.Running)
            or nameof(TileViewModel.IsInstalling)
            or nameof(TileViewModel.Hero))
        {
            ApplyHero((TileViewModel)sender!);
        }
    }

    /// <summary>大图的文字位与底色都由当前选中的区服派生。</summary>
    /// <summary>没有主视觉时（外部游戏还没接到 key art），在大图区中间放一个小图标占位。</summary>
    public BitmapImage? HeroFallbackIcon =>
        Hero is null ? SelectedTile?.Icon : null;

    public Visibility HeroFallbackVisibility =>
        HeroFallbackIcon is null ? Visibility.Collapsed : Visibility.Visible;

    private void ApplyHero(TileViewModel tile)
    {
        if (!ReferenceEquals(tile, _heroTile))
        {
            return;
        }

        Hero = tile.Hero ?? (_heroes.TryGetValue(tile.Key, out var hero) ? hero : null);
        HeroFallbackBrush = tile.HeaderBrush;
        RailAccentBrush = tile.HeaderBrush;
        HeroName = tile.Name;
        HeroRegion = tile.RegionLabel;
        OnPropertyChanged(nameof(HeroVisibility));
        OnPropertyChanged(nameof(HeroFallbackIcon));
        OnPropertyChanged(nameof(HeroFallbackVisibility));
    }

    /// <summary>拖动摆放：读出这款游戏上次落在哪一格（没拖过就 null）。</summary>
    public (int Column, int Row)? SavedSlot(string game) => _uiState.Slot(game);

    /// <summary>拖动摆放：记下这次落到哪一格，下次启动照这个位置摆。</summary>
    public void RememberSlot(string game, int column, int row) => _uiState.RememberSlot(game, column, row);

    private async Task LoadContentAsync(string key)
    {
        try
        {
            await Content.LoadAsync(key);
        }
        catch (Exception ex)
        {
            // 内容区是增量信息，加载失败不能影响启动游戏
            Diagnostics.AppLog.Write($"内容加载失败 {key}: {ex}");
        }
    }

    /// <summary>点轨道磁贴：直接切到这款游戏上次停留的区服。</summary>
    public void SelectGroup(GameGroupViewModel group) => SelectedTile = group.ActiveTile;

    /// <summary>右键菜单：只改这一块磁贴的大小，别的磁贴不动。</summary>
    public void SetTileSize(GameGroupViewModel group, GameTileSize size) => group.TileSize = size;

    /// <summary>点标题栏的按钮：在国服 / 国际服之间切换当前这款游戏。</summary>
    public void ToggleRegion()
    {
        var group = CurrentGroup;
        if (group is null || group.Other is not { } next)
        {
            return;
        }
        group.ActiveTile = next;
        SelectedTile = next;
    }

    /// <summary>点贴在磁贴右边的窄条：换到另一个区服，并停在这款游戏上。</summary>
    public void SwitchRegion(GameGroupViewModel group)
    {
        if (group.NextRegion() is not { } next)
        {
            return;
        }
        group.ActiveTile = next;
        SelectedTile = next;
    }

    public async Task InitializeAsync()
    {
        try
        {
            var info = await CoreClient.CallAsync<CoreInfo>("core.info");
            CoreVersion = info?.Version ?? string.Empty;
            Language = info?.Language ?? Language;

            var settings = await CoreClient.CallAsync<CoreSettings>("settings.get");
            InstallRoot = settings?.InstallRoot ?? string.Empty;
            Concurrency = settings?.Concurrency ?? 4;
            DownloadLimitKbps = settings?.DownloadLimitKbps ?? 0;

            Merge(await CoreClient.CallAsync<List<TileDto>>("catalog.list"));
            RebuildGroups();
            SelectedTile = ResolveStartTile();

            // 启动直接读本地缓存：图标 / 字标 / 大图不等网络先上屏，断网也是完整界面
            await LoadLocalAssetsAsync();

            // 联网刷新版本信息；官方素材由 RefreshAsync 随后台刷新补上新图
            await RefreshAsync();
            StartProcessWatcher();
        }
        catch (Exception ex)
        {
            Diagnostics.AppLog.Write($"初始化失败: {ex}");
            StatusText = $"核心未能加载：{ex.Message}";
        }
    }

    /// <summary>启动落点：上次那块磁贴 → 任一已安装条目 → 第一条。</summary>
    private TileViewModel? ResolveStartTile()
    {
        foreach (var tile in Tiles)
        {
            if (_uiState.PreferredKey(tile.Game) == tile.Key)
            {
                return tile;
            }
        }
        return Tiles.FirstOrDefault(tile => tile.Installed) ?? Tiles.FirstOrDefault();
    }

    /// <summary>
    /// 启动秒开：直接读核心的本地素材清单（`assets.local`），不联网。
    /// 图标 / 字标 / 大图都在磁盘上，断网也应当看到完整界面。
    /// </summary>
    private async Task LoadLocalAssetsAsync()
    {
        try
        {
            ApplyAssets(await CoreClient.CallAsync<AssetsDto>("assets.local"), "本地素材");
        }
        catch (Exception ex)
        {
            // 本地素材都没有也不该挡住启动：图标区退回文字兜底
            Diagnostics.AppLog.Write($"本地素材读取失败: {ex}");
        }
    }

    /// <summary>
    /// 联网刷新官方素材。核心按系统语言请求 getGames，中文环境拿到中文素材；
    /// 国际服原神官方没有中文字标，用国服那张顶上。拉取失败时核心会回退到本地已有路径。
    /// </summary>
    private async Task LoadAssetsAsync()
    {
        try
        {
            ApplyAssets(await CoreClient.CallAsync<AssetsDto>("assets.ensure"), "官方素材");
        }
        catch (Exception ex)
        {
            // 字标是装饰信息，失败就继续用文字标题
            Diagnostics.AppLog.Write($"字标加载失败: {ex}");
        }
    }

    /// <summary>把一份素材路径表变成 BitmapImage 并铺到磁贴上；本地缓存与联网刷新共用这条路径。</summary>
    private void ApplyAssets(AssetsDto? assets, string source)
    {
        if (assets is null)
        {
            return;
        }
        if (assets.Language is { Length: > 0 } language)
        {
            Language = language;
        }

        var loaded = LoadImages(assets.Logos, _logos)
            + LoadImages(assets.Icons, _icons)
            + LoadImages(assets.Backgrounds, _heroes);
        ApplyAssetsToTiles();
        Diagnostics.AppLog.Write($"{source}：language={Language} images={loaded}");
        if (assets.Failures is { Count: > 0 } failures)
        {
            Diagnostics.AppLog.Write($"官方素材缺失 {failures.Count} 个：{string.Join(", ", failures.Select(f => f.Region))}");
        }
    }

    /// <summary>只换文件还在的图：路径失效时保留旧图，避免界面退回空白。</summary>
    private static int LoadImages(Dictionary<string, string>? paths, Dictionary<string, BitmapImage> target)
    {
        var loaded = 0;
        foreach (var (key, path) in paths ?? new Dictionary<string, string>())
        {
            if (string.IsNullOrEmpty(path) || !System.IO.File.Exists(path))
            {
                continue;
            }
            target[key] = CreateImage(path, key);
            loaded++;
        }
        return loaded;
    }

    private static BitmapImage CreateImage(string path, string key)
    {
        var image = new BitmapImage(new Uri(path));
        image.ImageFailed += (_, args) =>
            Diagnostics.AppLog.Write($"图片解码失败 {key}: {args.ErrorMessage}");
        return image;
    }

    private void ApplyAssetsToTiles()
    {
        foreach (var tile in Tiles)
        {
            if (LogoKeys.TryGetValue(tile.Game, out var keys))
            {
                var preferred = IsChinese ? keys.Cn : keys.Global;
                if (_logos.TryGetValue(preferred, out var image) || _logos.TryGetValue(keys.Global, out image))
                {
                    tile.Logo = image;
                }
            }
            if (_heroes.TryGetValue(tile.Key, out var hero))
            {
                tile.Hero = hero;
            }
            if (_icons.TryGetValue(tile.Key, out var icon))
            {
                tile.Icon = icon;
            }
        }

        // 大图是异步到的，当前选中那款要立刻换上，不能等下一次切游戏
        if (SelectedTile is { } selected)
        {
            ApplyHero(selected);
        }
    }

    public async Task RefreshAsync()
    {
        if (IsRefreshing)
        {
            return;
        }
        IsRefreshing = true;
        StatusText = "正在检查新版本…";
        try
        {
            Merge(await CoreClient.CallAsync<List<TileDto>>("catalog.refresh"));
            await ReconcileTasksAsync();
            await Content.RefreshAsync();
            // 顺手刷新官方素材：后台跑，不阻塞刷新按钮；新图到了原地替换
            _ = LoadAssetsAsync();
            var failures = Tiles.Count(tile => tile.HasError);
            StatusText = failures == 0
                ? $"已同步官方版本信息 · {DateTime.Now:HH:mm}"
                : $"{failures} 个条目暂时取不到版本（稍后重试或手动指定目录）";
        }
        catch (CoreException ex)
        {
            StatusText = ex.Message;
        }
        finally
        {
            IsRefreshing = false;
        }
    }

    /// <summary>
    /// 启动游戏。部分客户端（原神等）的 exe 清单要求管理员权限，普通启动会返回
    /// `elevation_required`，由界面询问后用 <paramref name="asAdmin"/> = true 重试。
    /// </summary>
    public async Task LaunchAsync(TileViewModel tile, bool asAdmin = false)
    {
        try
        {
            await CoreClient.CallAsync<LaunchResult>("game.launch", new { key = tile.Key, asAdmin });
            tile.MarkRunning(true);
            StatusText = $"已启动 {tile.Name}";
        }
        catch (CoreException ex)
        {
            StatusText = ex.Message;
            throw;
        }
    }

    /// <summary>缺安装目录时抛 `install_root_required`，由界面引导选择目录。</summary>
    public async Task InstallAsync(TileViewModel tile, bool update)
    {
        var mode = update ? "update" : "install";
        var start = await CoreClient.CallAsync<InstallStart>("task.install", new { key = tile.Key, mode });
        if (start is null)
        {
            return;
        }
        tile.BeginInstall(start.TaskId, start.Version);
        StatusText = $"{(update ? "覆盖安装" : "安装")} {tile.Name} 至 {start.Version}";
    }

    /// <summary>
    /// 只检查一个条目的官方版本：返回发现的新版本号；已是最新或失败返回 null。
    /// 检查完磁贴会立刻刷新（红点、按钮文案都跟着变）。
    /// </summary>
    public async Task<string?> CheckUpdateAsync(TileViewModel tile)
    {
        try
        {
            StatusText = $"正在检查 {tile.Name} 的版本…";
            var list = await CoreClient.CallAsync<List<TileDto>>("catalog.refresh", new { keys = new[] { tile.Key } });
            if (list is not null)
            {
                Merge(list);
            }

            var updated = Tiles.FirstOrDefault(item => item.Key == tile.Key) ?? tile;
            if (updated.UpdateAvailable)
            {
                StatusText = $"{tile.Name} 有新版本 {updated.LatestVersion}";
                return updated.LatestVersion;
            }

            StatusText = $"{tile.Name} 已是最新版本";
            return null;
        }
        catch (CoreException ex)
        {
            StatusText = $"检查 {tile.Name} 更新失败：{ex.Message}";
            return null;
        }
    }

    /// <summary>卸载一款游戏：删目录 + 清记录，然后把磁贴刷新成未安装。</summary>
    public async Task<UninstallResultDto?> UninstallGameAsync(TileViewModel tile)
    {
        var result = await CoreClient.CallAsync<UninstallResultDto>("game.uninstall", new { key = tile.Key });
        var list = await CoreClient.CallAsync<List<TileDto>>("catalog.list");
        if (list is not null)
        {
            Merge(list);
        }
        return result;
    }

    /// <summary>删除启动器：核心清数据目录并安排删程序目录，随后由界面退出。</summary>
    public async Task DeleteAppAsync()
    {
        await CoreClient.CallAsync<UninstallResultDto>("app.uninstall");
    }

    public async Task CancelAsync(TileViewModel tile)
    {
        await Task.Run(() => CoreClient.CallRaw("task.cancel", new { key = tile.Key }));
        StatusText = $"已请求取消 {tile.Name} 的任务";
    }

    public async Task RevealAsync(TileViewModel tile)
    {
        await Task.Run(() => CoreClient.CallRaw("shell.reveal", new { key = tile.Key }));
    }

    /// <summary>返回 null 表示成功，否则是给用户看的错误说明。</summary>
    public async Task<string?> SetPathAsync(TileViewModel tile, string path)
    {
        try
        {
            var wrapper = await CoreClient.CallAsync<TileWrapper>("library.setPath", new { key = tile.Key, path });
            if (wrapper?.Tile is { } dto)
            {
                tile.Apply(dto);
            }
            await ReconcileTasksAsync();
            StatusText = $"已指定 {tile.Name} 的安装目录";
            return null;
        }
        catch (CoreException ex)
        {
            return ex.Message;
        }
    }

    public async Task SaveSettingsAsync(string? root, int concurrency, int downloadLimitKbps)
    {
        var settings = await CoreClient.CallAsync<CoreSettings>("settings.update", new
        {
            patch = new { installRoot = root, concurrency, downloadLimitKbps },
        });
        InstallRoot = settings?.InstallRoot ?? string.Empty;
        Concurrency = settings?.Concurrency ?? concurrency;
        DownloadLimitKbps = settings?.DownloadLimitKbps ?? downloadLimitKbps;
    }

    private void OnProgress(TaskProgress progress)
    {
        var tile = Tiles.FirstOrDefault(item => item.Key == progress.Key);
        if (tile is null)
        {
            return;
        }

        switch (progress.Phase)
        {
            case "downloading":
                tile.ApplyDownload(progress);
                break;
            case "extracting":
                tile.ApplyExtract(progress);
                break;
            case "completed":
                tile.FinishInstall(string.Empty);
                StatusText = $"{tile.Name} {progress.Message}";
                _ = RefreshQuietAsync();
                break;
            case "cancelled":
                // 取消是用户主动行为，不该显示成红色错误
                tile.FinishInstall(string.Empty);
                StatusText = $"{tile.Name} 的任务已取消";
                _ = RefreshQuietAsync();
                break;
            case "failed":
                tile.FinishInstall(progress.Message);
                StatusText = $"{tile.Name} 失败：{progress.Message}";
                break;
        }
    }

    private async Task RefreshQuietAsync()
    {
        try
        {
            Merge(await CoreClient.CallAsync<List<TileDto>>("catalog.list"));
            await ReconcileTasksAsync();
        }
        catch (CoreException)
        {
            // 静默刷新失败不影响已有界面
        }
    }

    /// <summary>
    /// 用核心侧的任务表校正界面：任务还在跑就恢复进度，任务没了就收起「取消」态。
    /// 只靠事件驱动的话，漏掉一个 completed 事件按钮就会永远停在「取消」。
    /// </summary>
    private async Task ReconcileTasksAsync()
    {
        List<TaskSummaryDto>? tasks;
        try
        {
            tasks = await CoreClient.CallAsync<List<TaskSummaryDto>>("task.list");
        }
        catch (CoreException)
        {
            return;
        }

        var active = new Dictionary<string, TaskSummaryDto>();
        foreach (var task in tasks ?? [])
        {
            if (task.Phase is "pending" or "downloading" or "extracting")
            {
                active[task.Key] = task;
            }
        }

        foreach (var tile in Tiles)
        {
            if (active.TryGetValue(tile.Key, out var summary))
            {
                tile.ResumeTask(summary);
            }
            else
            {
                tile.EndTask();
            }
        }
    }

    /// <summary>上一次合并时的数据指纹：一模一样就不再触发属性变更（避免启动时整块刷新）。</summary>
    private string _tileSignature = string.Empty;

    private void Merge(List<TileDto>? dtos)
    {
        if (dtos is null)
        {
            return;
        }
        // 版本、安装状态、素材路径都没变：什么都不用做，界面保持原样
        var signature = System.Text.Json.JsonSerializer.Serialize(dtos);
        if (Tiles.Count > 0 && signature == _tileSignature)
        {
            return;
        }
        _tileSignature = signature;

        foreach (var dto in dtos)
        {
            var tile = Tiles.FirstOrDefault(item => item.Key == dto.Key);
            if (tile is null)
            {
                // 用 DTO 直接构造：主视觉的路径依赖 Key，必须在入集合前就绪
                tile = new TileViewModel(dto);
                Tiles.Add(tile);
                continue;
            }
            tile.Apply(dto);
        }
    }

    private void RebuildGroups()
    {
        Groups.Clear();
        foreach (var game in Tiles.Select(tile => tile.Game).Distinct())
        {
            var regions = Tiles.Where(tile => tile.Game == game).ToList();
            if (regions.Count == 0)
            {
                continue;
            }

            // 每条轨道各自落回上次停的区服；没记录就沿用第一条
            var remembered = _uiState.PreferredKey(game);
            var active = regions.FirstOrDefault(tile => tile.Key == remembered) ?? regions[0];
            Groups.Add(new GameGroupViewModel(game, regions)
            {
                ActiveTile = active,
                IsActive = SelectedTile is not null && SelectedTile.Game == game,
            });
        }
    }

    /// <summary>游戏由外部（例如官方启动器）拉起时，也要能反映「运行中」。</summary>
    private void StartProcessWatcher()
    {
        if (_watching)
        {
            return;
        }
        _watching = true;
        _ = Task.Run(async () =>
        {
            while (true)
            {
                await Task.Delay(TimeSpan.FromSeconds(8));
                Dictionary<string, bool>? states;
                try
                {
                    // 一次快照回答全部磁贴，不再逐条查询
                    states = await CoreClient.CallAsync<Dictionary<string, bool>>("game.runningAll");
                }
                catch (CoreException)
                {
                    continue;
                }
                if (states is not null)
                {
                    ApplyRunningStates(states);
                }
            }
        });
    }

    /// <summary>集合只在 UI 线程上读写：轮询线程必须编组回来，否则会和 Merge 抢同一份 ObservableCollection。</summary>
    private void ApplyRunningStates(Dictionary<string, bool> states)
    {
        CoreClient.PostToUi(() =>
        {
            foreach (var tile in Tiles)
            {
                if (states.TryGetValue(tile.Key, out var running) && running != tile.Running)
                {
                    tile.MarkRunning(running);
                }
            }
        });
    }

    public sealed record TileWrapper(TileDto Tile);
}
