using System.Text.Json;

namespace c2Lab.App.Services;

/// <summary>
/// 记住「上次看的是哪款游戏、哪个区服」。放在本地应用数据里而不是核心设置里：
/// 它只影响界面落点，不影响安装与下载行为，坏了删掉即可。
/// </summary>
public sealed class UiStateStore
{
    private static readonly JsonSerializerOptions Options = new() { WriteIndented = true };

    private readonly string _path;

    public UiStateStore()
    {
        var dir = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "c2Lab");
        Directory.CreateDirectory(dir);
        _path = Path.Combine(dir, "ui-state.json");
        Load();
    }

    /// <summary>每个游戏上次停留的区服，值是磁贴键（如 `hk4e_global`）。</summary>
    public Dictionary<string, string> Regions { get; private set; } = new();

    public string? LastGame { get; private set; }

    /// <summary>用户拖动图标后落在的格子，值是 `列,行`（格坐标）。</summary>
    public Dictionary<string, string> Slots { get; private set; } = new();

    /// <summary>读一款游戏拖过之后的位置；没拖过返回 null，由界面按默认形状排。</summary>
    public (int Column, int Row)? Slot(string game)
    {
        if (!Slots.TryGetValue(game, out var text))
        {
            return null;
        }
        var parts = text.Split(',');
        if (parts.Length == 2 && int.TryParse(parts[0], out var column) && int.TryParse(parts[1], out var row))
        {
            return (column, row);
        }
        return null;
    }

    /// <summary>记一款游戏摆放的格子；和上次一样就不写盘。</summary>
    public void RememberSlot(string game, int column, int row)
    {
        var text = $"{column},{row}";
        if (Slots.TryGetValue(game, out var existing) && existing == text)
        {
            return;
        }
        Slots[game] = text;
        Save();
    }

    /// <summary>启动时的落点：优先上次那块磁贴，其次任一已安装条目，最后第一条。</summary>
    public string? PreferredKey(string currentGame) =>
        Regions.TryGetValue(currentGame, out var key) ? key : null;

    public void Remember(string game, string key)
    {
        var dirty = false;
        if (Regions.TryGetValue(game, out var existing) && existing == key)
        {
            if (LastGame == game)
            {
                return;
            }
        }
        else
        {
            Regions[game] = key;
            dirty = true;
        }

        if (LastGame != game)
        {
            LastGame = game;
            dirty = true;
        }
        if (dirty)
        {
            Save();
        }
    }

    /// <summary>把「上次哪款游戏、哪一服、图标摆在哪」一次性写盘（拖动结束后用）。</summary>
    public void SaveNow() => Save();

    private void Load()
    {
        try
        {
            if (!File.Exists(_path))
            {
                return;
            }
            var state = JsonSerializer.Deserialize<State>(File.ReadAllText(_path), Options);
            if (state is null)
            {
                return;
            }
            Regions = state.Regions ?? new Dictionary<string, string>();
            LastGame = state.LastGame;
        }
        catch
        {
            // 状态文件损坏只影响「记住上次」，不该让启动失败
            Regions = new Dictionary<string, string>();
            LastGame = null;
        }
    }

    private void Save()
    {
        try
        {
            File.WriteAllText(
                _path,
                JsonSerializer.Serialize(new State { LastGame = LastGame, Regions = Regions }, Options));
        }
        catch
        {
            // 写不进去就退化成本次会话内有效
        }
    }

    private sealed class State
    {
        public string? LastGame { get; set; }

        public Dictionary<string, string>? Regions { get; set; }
    }
}
