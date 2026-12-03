using System.Runtime.InteropServices;

namespace c2Lab.App.Services;

/// <summary>
/// 与 Rust 核心的唯一接触面：三个导出函数 + 每次调用都是 JSON 报文。
/// </summary>
internal static class NativeCore
{
    private const string Library = "c2lab_core";

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    private delegate void EventCallback(IntPtr payload);

    [DllImport(Library, CallingConvention = CallingConvention.Cdecl)]
    private static extern IntPtr ml_call(IntPtr request);

    [DllImport(Library, CallingConvention = CallingConvention.Cdecl)]
    private static extern void ml_free(IntPtr payload);

    [DllImport(Library, CallingConvention = CallingConvention.Cdecl)]
    private static extern void ml_set_event_callback(EventCallback? callback);

    /// <summary>
    /// 委托必须由托管侧强引用，否则被 GC 回收后原生侧会调用野指针。
    /// </summary>
    private static EventCallback? _callback;

    public static event Action<string>? EventReceived;

    public static void Attach(Action<string> handler)
    {
        EventReceived += handler;
        _callback ??= OnEvent;
        ml_set_event_callback(_callback);
    }

    private static void OnEvent(IntPtr payload)
    {
        if (payload == IntPtr.Zero)
        {
            return;
        }
        var json = Marshal.PtrToStringUTF8(payload);
        if (string.IsNullOrEmpty(json))
        {
            return;
        }
        try
        {
            EventReceived?.Invoke(json);
        }
        catch
        {
            // 回调里的异常不允许回到原生边界，否则整个进程会被拆掉
        }
    }

    public static string Call(string request)
    {
        var requestPtr = Marshal.StringToCoTaskMemUTF8(request);
        try
        {
            var responsePtr = ml_call(requestPtr);
            try
            {
                return Marshal.PtrToStringUTF8(responsePtr) ?? string.Empty;
            }
            finally
            {
                if (responsePtr != IntPtr.Zero)
                {
                    ml_free(responsePtr);
                }
            }
        }
        finally
        {
            Marshal.FreeCoTaskMem(requestPtr);
        }
    }
}
