using c2Lab.App.Models;
using c2Lab.App.Services;
using c2Lab.Diagnostics;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Windows.Storage.Pickers;
using WinRT.Interop;

namespace c2Lab.App.Dialogs;

public sealed partial class SettingsDialog : ContentDialog
{
    private readonly IntPtr _windowHandle;
    private long _cacheBytes;
    private bool _confirmClear;

    public SettingsDialog(IntPtr windowHandle, string installRoot, int concurrency, int downloadLimitKbps)
    {
        InitializeComponent();
        _windowHandle = windowHandle;
        RootBox.Text = installRoot;
        ConcurrencyBox.Value = concurrency;
        LimitBox.Value = downloadLimitKbps;
        _ = RefreshCacheAsync();
    }

    /// <summary>用户在设置里点了「删除启动器」：关掉对话框，由主窗口走二次确认。</summary>
    public bool DeleteLauncherRequested { get; private set; }

    private void OnDeleteLauncherClick(object sender, RoutedEventArgs e)
    {
        DeleteLauncherRequested = true;
        Hide();
    }

    /// <summary>统计下载缓存占用；核心不可用时只显示「—」，不挡住设置对话框。</summary>
    private async Task RefreshCacheAsync()
    {
        try
        {
            var info = await CoreClient.CallAsync<CacheInfoDto>("cache.info");
            _cacheBytes = info?.Bytes ?? 0;
            CacheText.Text = info is null ? "—" : $"{FormatSize(info.Bytes)} · {info.Files} 个文件";
            ClearCacheButton.IsEnabled = _cacheBytes > 0;
        }
        catch (Exception ex)
        {
            CacheText.Text = "读取失败";
            AppLog.Write($"读取下载缓存失败: {ex}");
        }
    }

    private async void OnClearCacheClick(object sender, RoutedEventArgs e)
    {
        if (!_confirmClear)
        {
            // 设置本身就是一个 ContentDialog，里面不能再弹一个：用「再点一次」确认
            _confirmClear = true;
            ClearCacheButton.Content = "确认清理";
            return;
        }

        _confirmClear = false;
        ClearCacheButton.Content = "清理";
        ClearCacheButton.IsEnabled = false;
        try
        {
            var result = await CoreClient.CallAsync<CacheClearDto>("cache.clear");
            CacheText.Text = $"已清理 {FormatSize(result?.FreedBytes ?? 0)}";
        }
        catch (CoreException ex)
        {
            // 比如「还有下载任务在跑」：把核心的原话显示出来
            CacheText.Text = ex.Message;
            ClearCacheButton.IsEnabled = true;
        }
        catch (Exception ex)
        {
            CacheText.Text = "清理失败";
            AppLog.Write($"清理下载缓存失败: {ex}");
            ClearCacheButton.IsEnabled = true;
        }
    }

    private static string FormatSize(long bytes)
    {
        if (bytes <= 0)
        {
            return "0 B";
        }
        double value = bytes;
        string[] units = { "B", "KB", "MB", "GB", "TB" };
        var unit = 0;
        while (value >= 1024 && unit < units.Length - 1)
        {
            value /= 1024;
            unit++;
        }
        return $"{value:0.#} {units[unit]}";
    }

    public string? InstallRoot =>
        string.IsNullOrWhiteSpace(RootBox.Text) ? null : RootBox.Text.Trim();

    public int Concurrency =>
        double.IsNaN(ConcurrencyBox.Value) ? 4 : (int)ConcurrencyBox.Value;

    /// <summary>下载限速（KB/s）；0 = 不限速。</summary>
    public int DownloadLimitKbps =>
        double.IsNaN(LimitBox.Value) ? 0 : (int)LimitBox.Value;

    private async void OnBrowseClick(object sender, RoutedEventArgs e)
    {
        var picker = new FolderPicker
        {
            CommitButtonText = "使用此目录",
            SuggestedStartLocation = PickerLocationId.ComputerFolder,
        };
        picker.FileTypeFilter.Add("*");
        InitializeWithWindow.Initialize(picker, _windowHandle);
        var folder = await picker.PickSingleFolderAsync();
        if (folder is not null)
        {
            RootBox.Text = folder.Path;
        }
    }
}
