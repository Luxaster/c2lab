using System.Collections.ObjectModel;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using c2Lab.App.Models;
using c2Lab.App.Services;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Media.Imaging;

namespace c2Lab.App.ViewModels;

/// <summary>
/// 侧边详情的官方内容：轮播、活动/公告/资讯、常用入口。
/// 每次切换区服都会重新加载；核心侧有 15 分钟缓存，这里用代次号防止慢请求覆盖新选择。
/// </summary>
public sealed partial class ContentViewModel : ObservableObject
{
    private int _generation;
    private string? _key;
    private readonly DispatcherTimer _carousel;
    private readonly BannerCacheStore _bannerCache = new();

    /// <summary>现在屏幕上是哪一服的轮播图：用来决定要不要先铺缓存。</summary>
    private string? _bannerKey;

    public ContentViewModel()
    {
        _carousel = new DispatcherTimer { Interval = TimeSpan.FromSeconds(6) };
        _carousel.Tick += (_, _) =>
        {
            if (Banners.Count > 1)
            {
                SelectedBannerIndex = (SelectedBannerIndex + 1) % Banners.Count;
            }
        };
    }

    public ObservableCollection<BannerItem> Banners { get; } = new();

    /// <summary>轮播手动翻页：小图活动框左右两个方按钮用。</summary>
    public void StepBanner(int delta)
    {
        if (Banners.Count == 0)
        {
            return;
        }
        SelectedBannerIndex = ((SelectedBannerIndex + delta) % Banners.Count + Banners.Count) % Banners.Count;
    }
    public ObservableCollection<PostItem> Activities { get; } = new();
    public ObservableCollection<PostItem> Announcements { get; } = new();
    public ObservableCollection<PostItem> Infos { get; } = new();
    public ObservableCollection<QuickLinkItem> QuickLinks { get; } = new();

    [ObservableProperty]
    public partial bool IsLoading { get; set; }

    [ObservableProperty]
    public partial bool HasContent { get; set; }

    [ObservableProperty]
    public partial bool HasBanners { get; set; }

    [ObservableProperty]
    public partial string ErrorText { get; set; } = string.Empty;

    [ObservableProperty]
    public partial bool HasError { get; set; }

    [ObservableProperty]
    public partial int SelectedBannerIndex { get; set; }

    public bool HasActivities => Activities.Count > 0;
    public bool HasAnnouncements => Announcements.Count > 0;
    public bool HasInfos => Infos.Count > 0;
    public bool HasQuickLinks => QuickLinks.Count > 0;

    public async Task LoadAsync(string key, bool force = false)
    {
        if (_key == key && HasContent && !force)
        {
            return;
        }
        _key = key;
        var generation = ++_generation;
        Reset();
        IsLoading = true;

        // 上一轮抓到的图先顶上，画面立刻有东西看；新图到了再逐张替换
        ShowCachedBanners(key);

        GameContentDto? content;
        try
        {
            content = await CoreClient.CallAsync<GameContentDto>("game.content", new { key, force });
        }
        catch (CoreException ex)
        {
            if (generation == _generation)
            {
                IsLoading = false;
                ErrorText = $"活动资讯暂时不可用：{ex.Message}";
                HasError = true;
            }
            return;
        }

        if (generation != _generation)
        {
            return;
        }
        if (content is null)
        {
            IsLoading = false;
            ErrorText = "活动资讯暂时不可用：核心返回了空内容";
            HasError = true;
            return;
        }

        Populate(content);
        IsLoading = false;
        HasContent = true;

        await LoadBannerImagesAsync(key, content, generation);
    }

    /// <summary>
    /// 逐个落盘再加载；任何一张失败都不影响文字资讯，也不清掉已经上屏的缓存图。
    /// 全部拿到后原地替换并写回索引，下一次进来就能直接用。
    /// </summary>
    private async Task LoadBannerImagesAsync(string key, GameContentDto content, int generation)
    {
        var fresh = new List<BannerItem>();
        var paths = new List<(string Path, string Link)>();
        var count = Math.Min(content.Banners.Count, 6);
        for (var i = 0; i < count; i++)
        {
            var banner = content.Banners[i];
            try
            {
                var result = await CoreClient.CallAsync<BannerImageResultDto>(
                    "game.bannerImage", new { key, url = banner.ImageUrl, index = i });
                if (generation != _generation)
                {
                    return;
                }
                if (result is not null && File.Exists(result.Path))
                {
                    fresh.Add(new BannerItem(result.Path, banner.Link, OpenLink));
                    paths.Add((result.Path, banner.Link));
                }
            }
            catch (Exception ex)
            {
                Diagnostics.AppLog.Write($"轮播图加载失败 {key}[{i}]: {ex.Message}");
            }
        }

        if (generation != _generation || fresh.Count == 0)
        {
            return;
        }

        // 原地换，不整组清空：清了会让活动框闪一下空白
        var changed = false;
        for (var i = 0; i < fresh.Count; i++)
        {
            if (i < Banners.Count && Banners[i].Path == fresh[i].Path)
            {
                continue;
            }
            if (i < Banners.Count)
            {
                Banners[i] = fresh[i];
            }
            else
            {
                Banners.Add(fresh[i]);
            }
            changed = true;
        }
        while (Banners.Count > fresh.Count)
        {
            Banners.RemoveAt(Banners.Count - 1);
            changed = true;
        }

        _bannerKey = key;
        HasBanners = Banners.Count > 0;
        _bannerCache.Set(key, paths);
        if (!changed)
        {
            return;
        }

        if (SelectedBannerIndex >= Banners.Count)
        {
            SelectedBannerIndex = 0;
        }
        if (Banners.Count > 1 && !_carousel.IsEnabled)
        {
            _carousel.Start();
        }
        OnPropertyChanged(nameof(HasBanners));
    }

    /// <summary>把某个区服上一次成功显示的图先铺上（没有就什么都不做）。</summary>
    private void ShowCachedBanners(string key)
    {
        if (_bannerKey == key && Banners.Count > 0)
        {
            return;
        }

        _bannerKey = key;
        var cached = _bannerCache.Get(key);
        Banners.Clear();
        foreach (var (path, link) in cached)
        {
            Banners.Add(new BannerItem(path, link, OpenLink));
        }
        HasBanners = Banners.Count > 0;
        SelectedBannerIndex = 0;
        if (Banners.Count > 1)
        {
            _carousel.Start();
        }
        OnPropertyChanged(nameof(HasBanners));
    }

    public async Task RefreshAsync()
    {
        if (_key is not null)
        {
            var key = _key;
            _key = null;
            await LoadAsync(key, force: true);
        }
    }

    private void Populate(GameContentDto content)
    {
        foreach (var post in content.Posts)
        {
            var target = post.Kind switch
            {
                "activity" => Activities,
                "announce" => Announcements,
                _ => Infos,
            };
            target.Add(new PostItem(post.Title, post.Date, post.Link, OpenLink));
        }

        foreach (var media in content.Media)
        {
            if (media.Links.Count > 0)
            {
                foreach (var link in media.Links)
                {
                    // 官方偶尔给一条看不见字的入口（空串或零宽字符），落到界面上就是个空白按钮，直接丢掉
                    if (!HasVisibleText(link.Title))
                    {
                        continue;
                    }
                    QuickLinks.Add(new QuickLinkItem(link.Title.Trim(), link.Link, OpenLink));
                }
            }
            else if (!string.IsNullOrWhiteSpace(media.Link)
                && QuickLinks.All(item => item.Title != "官方社区"))
            {
                // 官方给了多个没有名字的入口时，只保留第一条，避免出现一串同名的「官方社区」
                QuickLinks.Add(new QuickLinkItem("官方社区", media.Link, OpenLink));
            }
        }

        OnPropertyChanged(nameof(HasActivities));
        OnPropertyChanged(nameof(HasAnnouncements));
        OnPropertyChanged(nameof(HasInfos));
        OnPropertyChanged(nameof(HasQuickLinks));
    }

    private void Reset()
    {
        _carousel.Stop();
        Banners.Clear();
        Activities.Clear();
        Announcements.Clear();
        Infos.Clear();
        QuickLinks.Clear();
        HasContent = false;
        HasBanners = false;
        ErrorText = string.Empty;
        HasError = false;
        SelectedBannerIndex = 0;
        OnPropertyChanged(nameof(HasActivities));
        OnPropertyChanged(nameof(HasAnnouncements));
        OnPropertyChanged(nameof(HasInfos));
        OnPropertyChanged(nameof(HasQuickLinks));
    }

    /// <summary>标题里至少有一个人眼能看见的字符（排除空白、控制符与零宽字符）。</summary>
    private static bool HasVisibleText(string? text)
    {
        if (string.IsNullOrEmpty(text))
        {
            return false;
        }
        foreach (var ch in text)
        {
            if (!char.IsWhiteSpace(ch) && !char.IsControl(ch) && ch is not ('\u200B' or '\u200C' or '\u200D' or '\uFEFF'))
            {
                return true;
            }
        }
        return false;
    }

    private static void OpenLink(string url)
    {
        if (string.IsNullOrWhiteSpace(url))
        {
            return;
        }
        _ = Task.Run(() =>
        {
            try
            {
                CoreClient.CallRaw("shell.openLink", new { url });
            }
            catch (CoreException ex)
            {
                Diagnostics.AppLog.Write($"打开链接失败: {ex.Message}");
            }
        });
    }
}

public sealed partial class BannerItem : ObservableObject
{
    public BannerItem(string path, string link, Action<string> open)
    {
        Path = path;
        Image = new BitmapImage(new Uri(path));
        OpenCommand = new RelayCommand(() => open(link));
    }

    /// <summary>本地缓存文件路径：同一张图不再重复替换，避免轮播无谓地滑一下。</summary>
    public string Path { get; }

    public BitmapImage Image { get; }

    public IRelayCommand OpenCommand { get; }
}

public sealed partial class PostItem : ObservableObject
{
    public PostItem(string title, string date, string link, Action<string> open)
    {
        Title = title;
        Date = date;
        OpenCommand = new RelayCommand(() => open(link));
    }

    public string Title { get; }
    public string Date { get; }
    public IRelayCommand OpenCommand { get; }
}

public sealed partial class QuickLinkItem : ObservableObject
{
    public QuickLinkItem(string title, string link, Action<string> open)
    {
        Title = title;
        OpenCommand = new RelayCommand(() => open(link));
    }

    public string Title { get; }
    public IRelayCommand OpenCommand { get; }
}
