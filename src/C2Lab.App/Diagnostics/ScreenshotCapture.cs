using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Media.Imaging;
using Windows.Graphics.Imaging;
using Windows.Storage;

namespace c2Lab.Diagnostics;

/// <summary>
/// 仅用于文档与自检：把窗口内容渲染成 PNG（`c2Lab.exe --screenshot 路径`）。
/// 正常启动不会走到这里。
/// </summary>
internal static class ScreenshotCapture
{
    public static async Task<bool> CaptureAsync(UIElement element, string path)
    {
        try
        {
            var bitmap = new RenderTargetBitmap();
            await bitmap.RenderAsync(element);

            var pixels = await bitmap.GetPixelsAsync();
            var folder = await StorageFolder.GetFolderFromPathAsync(Path.GetDirectoryName(Path.GetFullPath(path))!);
            var file = await folder.CreateFileAsync(
                Path.GetFileName(path),
                CreationCollisionOption.ReplaceExisting);

            using var stream = await file.OpenAsync(FileAccessMode.ReadWrite);
            var encoder = await BitmapEncoder.CreateAsync(BitmapEncoder.PngEncoderId, stream);
            var bytes = System.Runtime.InteropServices.WindowsRuntime.WindowsRuntimeBufferExtensions
                .ToArray(pixels);
            encoder.SetPixelData(
                BitmapPixelFormat.Bgra8,
                BitmapAlphaMode.Premultiplied,
                (uint)bitmap.PixelWidth,
                (uint)bitmap.PixelHeight,
                96,
                96,
                bytes);
            await encoder.FlushAsync();
            return true;
        }
        catch
        {
            return false;
        }
    }
}
