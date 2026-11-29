using System;
using System.Drawing;
using System.IO;
using System.Windows;
using Forms = System.Windows.Forms;

namespace NowSub.Desktop
{
    internal sealed class DesktopTray : IDisposable
    {
        private readonly Application app;
        private readonly PreviewWindow window;
        private readonly Forms.ContextMenuStrip menu = new();
        private readonly Forms.NotifyIcon icon;
        private readonly Icon image;
        private readonly Forms.ToolStripMenuItem visibility;
        private long? lastLeftClick;

        public DesktopTray(Application app, PreviewWindow window)
        {
            this.app = app;
            this.window = window;
            window.CloseToTray = true;
            visibility = new Forms.ToolStripMenuItem("显示实时字幕");
            var settings = new Forms.ToolStripMenuItem("设置");
            var exit = new Forms.ToolStripMenuItem("退出 NowSub");
            visibility.Click += (_, _) => _ = app.Dispatcher.InvokeAsync(ToggleWindow);
            settings.Click += (_, _) => _ = app.Dispatcher.InvokeAsync(window.ShowSettings);
            exit.Click += (_, _) => _ = app.Dispatcher.InvokeAsync(Exit);
            menu.Items.AddRange(new Forms.ToolStripItem[] { visibility, settings, new Forms.ToolStripSeparator(), exit });
            menu.Opening += (_, _) => visibility.Text = WindowShown ? "隐藏实时字幕" : "显示实时字幕";
            app.SessionEnding += OnSessionEnding;

            image = LoadIcon();
            icon = new Forms.NotifyIcon
            {
                Icon = image,
                Text = "NowSub 实时字幕",
                ContextMenuStrip = menu,
            };
            icon.MouseClick += (_, args) =>
            {
                if (args.Button != Forms.MouseButtons.Left) return;
                long now = Environment.TickCount64;
                if (lastLeftClick is long previous && now - previous < Forms.SystemInformation.DoubleClickTime) return;
                lastLeftClick = now;
                _ = app.Dispatcher.InvokeAsync(ToggleWindow);
            };
            icon.Visible = true;
        }

        internal static Icon LoadIcon()
        {
            using Stream data = typeof(DesktopTray).Assembly.GetManifestResourceStream("NowSub.TrayIcon");
            using var source = new Icon(data, 16, 16);
            return (Icon)source.Clone();
        }

        private bool WindowShown => window.IsVisible && window.WindowState != WindowState.Minimized;

        private void ToggleWindow()
        {
            if (WindowShown)
            {
                window.Hide();
                return;
            }
            window.WindowState = WindowState.Normal;
            window.ShowCaption();
            window.Activate();
        }

        private void OnSessionEnding(object sender, SessionEndingCancelEventArgs args) =>
            window.CloseToTray = false;

        private void Exit()
        {
            window.CloseToTray = false;
            app.Shutdown();
        }

        public void Dispose()
        {
            app.SessionEnding -= OnSessionEnding;
            icon.Visible = false;
            icon.Dispose();
            menu.Dispose();
            image.Dispose();
        }
    }
}
