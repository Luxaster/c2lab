using c2Lab.App.Services;
using c2Lab.Diagnostics;
using Microsoft.UI.Dispatching;
using Microsoft.UI.Xaml;

namespace c2Lab.App;

public partial class App : Application
{
    public App()
    {
        InitializeComponent();
        UnhandledException += OnUnhandledException;
    }

    protected override void OnLaunched(LaunchActivatedEventArgs args)
    {
        CoreClient.Initialize(DispatcherQueue.GetForCurrentThread());
        var window = new MainWindow();
        window.Activate();

        // 文档/自检用：渲染窗口内容到 PNG 后退出，正常启动不带这个参数
        var allArguments = string.Join(' ', Environment.GetCommandLineArgs());
        var mixedPath = ScreenshotPath(allArguments, "--screenshot-mixed")
            ?? ScreenshotPath(args.Arguments, "--screenshot-mixed");
        var secondPath = ScreenshotPath(allArguments, "--screenshot-second")
            ?? ScreenshotPath(args.Arguments, "--screenshot-second");
        var pickerPath = ScreenshotPath(allArguments, "--screenshot-picker")
            ?? ScreenshotPath(args.Arguments, "--screenshot-picker");
        var slidePath = ScreenshotPath(allArguments, "--screenshot-slide")
            ?? ScreenshotPath(args.Arguments, "--screenshot-slide");
        var screenshotPath = mixedPath
            ?? secondPath
            ?? pickerPath
            ?? slidePath
            ?? ScreenshotPath(allArguments, "--screenshot")
            ?? ScreenshotPath(args.Arguments, "--screenshot");
        // 自检时指定选中哪个条目，例如 --game nap_cn；正常启动不带
        var gameKey = ArgumentValue(allArguments, "--game")
            ?? ArgumentValue(args.Arguments, "--game");
        if (screenshotPath is not null)
        {
            // 自检取景：主界面 / 切服 / 换游戏 / 大小混排 / 轮播滑动中
            _ = window.CaptureThenExitAsync(
                screenshotPath,
                switchRegion: pickerPath is not null,
                mixTileSizes: mixedPath is not null,
                selectSecond: secondPath is not null,
                slideShot: slidePath is not null,
                selectKey: gameKey);
        }
    }

    /// <summary>取 `--flag value` 里的值；只用于自检参数。</summary>
    private static string? ArgumentValue(string arguments, string flag)
    {
        var parts = arguments.Split(' ', StringSplitOptions.RemoveEmptyEntries);
        for (var i = 0; i < parts.Length - 1; i++)
        {
            if (string.Equals(parts[i], flag, StringComparison.OrdinalIgnoreCase))
            {
                return parts[i + 1].Trim('"');
            }
        }
        return null;
    }

    private static string? ScreenshotPath(string arguments, string flag = "--screenshot")
    {
        var index = arguments.IndexOf(flag, StringComparison.OrdinalIgnoreCase);
        if (index < 0)
        {
            return null;
        }
        var rest = arguments[(index + flag.Length)..].Trim().Trim('"');
        return string.IsNullOrWhiteSpace(rest) ? null : rest.Trim('"');
    }

    private static void OnUnhandledException(object sender, Microsoft.UI.Xaml.UnhandledExceptionEventArgs e)
    {
        // UI 线程的异常不能静默吞掉，至少留下可追查的日志
        try
        {
            var dir = Path.Combine(
                Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                "c2Lab",
                "logs");
            Directory.CreateDirectory(dir);
            File.AppendAllText(
                Path.Combine(dir, "ui.log"),
                $"[{DateTime.Now:yyyy-MM-dd HH:mm:ss}] {e.Exception}{Environment.NewLine}");
        }
        catch
        {
            // 日志失败不再抛出，避免掩盖原始异常
        }
    }
}
