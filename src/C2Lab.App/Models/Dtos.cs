using System.Text.Json;

namespace c2Lab.App.Models;

/// <summary>核心返回的磁贴数据（与 Rust 侧 TileDto 一一对应）。</summary>
public sealed record TileDto(
    string Key,
    string Game,
    string Region,
    string RegionLabel,
    string Name,
    string NameEn,
    string ExeName,
    string Accent,
    bool Installed,
    string? InstallPath,
    string? LocalVersion,
    string? InstallSource,
    string? LatestVersion,
    string? DownloadVersion,
    long PackageSize,
    bool UpdateAvailable,
    bool UpdateApplicable,
    bool Running,
    bool SyncSupported,
    bool DownloadSupported,
    string? Error,
    string? Conflict,
    string? PreDownloadVersion);

public sealed record CoreInfo(string Version, string DataDir, int ArtSetVersion, string? Language = null);

/// <summary>
/// 按系统语言同步下来的官方素材：`Logos` 是带语言的字标（中文环境拿到中文 LOGO），
/// `Icons` 是方形游戏图标（游戏框用它），`Backgrounds` 是各区服的版本大图，
/// `Names` 是官方译名，`Language` 是实际使用的接口语言。
/// </summary>
public sealed record AssetsDto(
    string? Language,
    Dictionary<string, string>? Logos,
    Dictionary<string, string>? Backgrounds,
    Dictionary<string, string>? Names,
    List<AssetFailure>? Failures,
    Dictionary<string, string>? Icons = null);

public sealed record AssetFailure(string Region, string Message);

public sealed record CoreSettings(
    string? InstallRoot,
    int Concurrency,
    int DownloadLimitKbps,
    Dictionary<string, string>? ExtraArgs,
    Dictionary<string, string>? Paths,
    string? LastTile);

public sealed record InstallStart(long TaskId, string Version);

public sealed record LaunchResult(bool Running);

/// <summary>核心侧任务快照（task.list），用于把前端状态对齐到真实任务。</summary>
public sealed record TaskSummaryDto(
    long TaskId,
    string Key,
    string Kind,
    string Phase,
    long Done,
    long Total);

public sealed record TaskProgress(
    long TaskId,
    string Key,
    string Kind,
    string Phase,
    string Message,
    long Done,
    long Total,
    long Speed,
    string? Current);

/// <summary>核心返回 `ok:false` 时抛出，`Code` 用于分支处理（例如缺安装目录）。</summary>
public sealed class CoreException : Exception
{
    public CoreException(string code, string message) : base(message)
    {
        Code = code;
    }

    public string Code { get; }
}

// ---------- 官方首页内容（getGameContent 归一化后的形状） ----------

/// <summary>一个区服的轮播图、活动/公告/资讯、社媒入口。</summary>
public sealed record GameContentDto(
    List<ContentBannerDto> Banners,
    List<ContentPostDto> Posts,
    List<ContentMediaDto> Media)
{
    public static GameContentDto Empty { get; } = new(new(), new(), new());
}

public sealed record ContentBannerDto(string ImageUrl, string Link);

/// <summary>帖子条目。Kind 已归一化成 activity / announce / info。</summary>
public sealed record ContentPostDto(string Kind, string Title, string Link, string Date);

public sealed record ContentMediaLinkDto(string Title, string Link);

/// <summary>社媒入口（米游社、充值中心等），带可下载的图标和二维码。</summary>
public sealed record ContentMediaDto(
    string Title,
    string Link,
    string IconUrl,
    string QrUrl,
    string QrDesc,
    List<ContentMediaLinkDto> Links);

public sealed record BannerImageResultDto(string Path);

/// <summary>卸载结果（game.uninstall / app.uninstall）。</summary>
public sealed record UninstallResultDto(bool Removed, string? Path, string? Via, bool? Leftover, string? Failure);

/// <summary>下载缓存占用：设置对话框里显示「缓存 12.3 GB · 42 个文件」。</summary>
public sealed record CacheInfoDto(string Path, long Bytes, long Files);

/// <summary>清理下载缓存的结果。</summary>
public sealed record CacheClearDto(long FreedBytes, long Files);

internal sealed class JsonPayload
{
    public static readonly JsonSerializerOptions Options = new()
    {
        PropertyNameCaseInsensitive = true,
    };
}
