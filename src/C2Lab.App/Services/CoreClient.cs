using System.Text.Json;
using c2Lab.App.Models;
using Microsoft.UI.Dispatching;

namespace c2Lab.App.Services;

/// <summary>
/// 命令调用与事件订阅的封装。所有调用都在线程池上执行，进度事件被编组回 UI 线程。
/// </summary>
public static class CoreClient
{
    private static DispatcherQueue? _dispatcher;

    public static event Action<TaskProgress>? Progress;

    public static void Initialize(DispatcherQueue dispatcher)
    {
        _dispatcher = dispatcher;
        NativeCore.Attach(OnNativeEvent);
    }

    private static void OnNativeEvent(string json)
    {
        TaskProgress? progress;
        try
        {
            progress = JsonSerializer.Deserialize<TaskProgress>(json, JsonPayload.Options);
        }
        catch (JsonException)
        {
            return;
        }
        if (progress is null)
        {
            return;
        }

        if (_dispatcher is null || _dispatcher.HasThreadAccess)
        {
            Progress?.Invoke(progress);
            return;
        }
        _dispatcher.TryEnqueue(() => Progress?.Invoke(progress));
    }

    /// <summary>把一段需要在 UI 线程执行的动作排到界面线程。</summary>
    public static void PostToUi(Action action)
    {
        if (_dispatcher is null || _dispatcher.HasThreadAccess)
        {
            action();
            return;
        }
        _dispatcher.TryEnqueue(() => action());
    }

    public static T? Call<T>(string command, object? args = null) where T : class
    {
        var data = CallRaw(command, args);
        return data.ValueKind is JsonValueKind.Null or JsonValueKind.Undefined
            ? null
            : data.Deserialize<T>(JsonPayload.Options);
    }

    public static async Task<T?> CallAsync<T>(string command, object? args = null) where T : class
    {
        return await Task.Run(() => Call<T>(command, args)).ConfigureAwait(true);
    }

    public static JsonElement CallRaw(string command, object? args = null)
    {
        var request = JsonSerializer.Serialize(new { cmd = command, args = args ?? new { } });
        var responseText = NativeCore.Call(request);
        if (string.IsNullOrWhiteSpace(responseText))
        {
            throw new CoreException("empty_response", "核心没有返回任何数据（可能是 DLL 未加载）");
        }
        using var document = JsonDocument.Parse(responseText);
        var root = document.RootElement;

        if (!root.TryGetProperty("ok", out var ok) || !ok.GetBoolean())
        {
            var code = "core_error";
            var message = responseText;
            if (root.TryGetProperty("error", out var error))
            {
                code = error.TryGetProperty("code", out var codeNode) ? codeNode.GetString() ?? code : code;
                message = error.TryGetProperty("message", out var messageNode)
                    ? messageNode.GetString() ?? message
                    : message;
            }
            throw new CoreException(code, message);
        }

        return root.TryGetProperty("data", out var data) ? data.Clone() : default;
    }
}
