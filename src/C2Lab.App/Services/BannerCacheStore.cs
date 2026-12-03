using System.Text.Json;

namespace c2Lab.App.Services;

/// <summary>
/// 记住每个区服上一次成功显示的那组活动图（本地文件路径 + 链接 + 顺序）。
/// 换区服或刷新时先用它把画面填上，等新图真到齐了再替换，避免「先空一片、再闪一下」。
/// 图片文件本身由核心存在 <c>cache/banners/{key}</c>，这里只记索引。
/// </summary>
public sealed class BannerCacheStore
{
    private static readonly JsonSerializerOptions Options = new() { WriteIndented = true };

    private readonly string _path;

    private Dictionary<string, List<Entry>> _entries;

    public BannerCacheStore()
    {
        var dir = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "c2Lab",
            "cache",
            "banners");
        Directory.CreateDirectory(dir);
        _path = Path.Combine(dir, "index.json");
        _entries = LoadFromDisk();
    }

    /// <summary>某一服上一次的轮播图；文件已经不在的条目会被剔掉。</summary>
    public IReadOnlyList<(string Path, string Link)> Get(string key)
    {
        if (!_entries.TryGetValue(key, out var list))
        {
            return Array.Empty<(string, string)>();
        }

        var alive = list.Where(entry => !string.IsNullOrEmpty(entry.Path) && File.Exists(entry.Path)).ToList();
        if (alive.Count != list.Count)
        {
            _entries[key] = alive;
            SaveToDisk();
        }

        return alive.Select(entry => (entry.Path!, entry.Link ?? string.Empty)).ToList();
    }

    /// <summary>新一轮图片全部落盘后记下来，供下次启动先用。</summary>
    public void Set(string key, IReadOnlyList<(string Path, string Link)> banners)
    {
        var list = banners
            .Where(banner => !string.IsNullOrEmpty(banner.Path))
            .Select(banner => new Entry { Path = banner.Path, Link = banner.Link })
            .ToList();

        if (_entries.TryGetValue(key, out var existing)
            && existing.Count == list.Count
            && existing.Zip(list).All(pair => pair.First.Path == pair.Second.Path && pair.First.Link == pair.Second.Link))
        {
            return;
        }

        _entries[key] = list;
        SaveToDisk();
    }

    private Dictionary<string, List<Entry>> LoadFromDisk()
    {
        try
        {
            if (!File.Exists(_path))
            {
                return new Dictionary<string, List<Entry>>();
            }
            return JsonSerializer.Deserialize<Dictionary<string, List<Entry>>>(File.ReadAllText(_path), Options)
                ?? new Dictionary<string, List<Entry>>();
        }
        catch
        {
            // 索引坏了只影响「先用旧图上屏」，删掉重建即可
            return new Dictionary<string, List<Entry>>();
        }
    }

    private void SaveToDisk()
    {
        try
        {
            File.WriteAllText(_path, JsonSerializer.Serialize(_entries, Options));
        }
        catch
        {
            // 写不进去就每次都重新抓，不影响显示
        }
    }

    private sealed class Entry
    {
        public string? Path { get; set; }

        public string? Link { get; set; }
    }
}
