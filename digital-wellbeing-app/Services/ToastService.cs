using System.Diagnostics;
using System.Drawing;
using System.Drawing.Imaging;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using Microsoft.Win32;
using Windows.Data.Xml.Dom;
using Windows.UI.Notifications;

namespace digital_wellbeing_app.Services
{
    /// <summary>
    /// Windows toasts through the notification API of the system, for both builds.
    ///
    /// A toast that has left the screen sits in the Notification Center, and a click there is not delivered
    /// to the toast object. Windows hands it to a COM class registered for the app instead, and starts Pulse
    /// first when it is not running. The Store package declares that class in its manifest. The Setup.exe
    /// install has no manifest, so <see cref="Initialize"/> writes the same registration under HKCU.
    ///
    /// The app ID, the class ID and the file locations are the ones Pulse 2.5.0 used (it used the
    /// Microsoft.Toolkit.Uwp.Notifications library), so an update keeps the one entry in the Windows
    /// notification settings and no old registration is left behind.
    /// </summary>
    public static class ToastService
    {
        /// <summary>The argument Windows starts Pulse with to deliver a click. The Store manifest has the same text.</summary>
        public const string ActivatedArgument = "-ToastActivated";

        // Same as ToastActivatorCLSID in Package.appxmanifest.
        private const string PackagedActivatorClsid = "FAC08368-4643-4DA0-AFB5-F05A1F4E7F04";

        // An app ID longer than this cannot be used for toasts that are scheduled; the old library hashed it.
        private const int AppIdMaxLength = 129;

        private static Action<string?>? _onClick;
        private static string? _aumid;

        /// <summary>
        /// Windows only shows a toast sent under this process's own app identity: the Store
        /// package's, or the one Velopack gives the Setup.exe install (its Start menu shortcut
        /// carries the same ID). A toast under any other ID is stored but never shown, so without
        /// an identity this is false and the alert goes to the tray balloon.
        /// </summary>
        public static bool HasIdentity => PackagedAppInfo.IsPackaged || ExplicitAppId() != null;

        /// <summary>
        /// Registers the click handler: the registry entries (Setup.exe install only) and the COM class
        /// Windows calls. <paramref name="onClick"/> gets the "action" value of the toast, on a COM thread.
        /// Call once, at startup, also when Pulse was started by <see cref="ActivatedArgument"/>.
        /// </summary>
        public static void Initialize(Action<string?> onClick)
        {
            _onClick = onClick;
            string clsid;
            if (PackagedAppInfo.IsPackaged)
            {
                clsid = PackagedActivatorClsid;
            }
            else
            {
                var aumid = AppUserModelId() ?? throw new InvalidOperationException("No app ID for notifications");
                clsid = GuidFromName(aumid);
                RegisterApp(aumid, clsid);
            }

            int hr = CoRegisterClassObject(new Guid(clsid), new ActivatorClassFactory(), ClsctxLocalServer, RegclsMultipleUse, out _);
            if (hr != 0)
                throw new InvalidOperationException($"CoRegisterClassObject for {clsid} failed with 0x{hr:X8}");
        }

        /// <summary>Shows one toast. Title and body are plain text; they are escaped here.</summary>
        public static void Show(string title, string body, string action)
        {
            var doc = new XmlDocument();
            var toast = doc.CreateElement("toast");
            toast.SetAttribute("launch", ToastLaunchArguments.Build(NotificationRouting.ArgumentName, action));
            var visual = doc.CreateElement("visual");
            var binding = doc.CreateElement("binding");
            binding.SetAttribute("template", "ToastGeneric");
            foreach (var line in new[] { title, body })
            {
                var text = doc.CreateElement("text");
                text.AppendChild(doc.CreateTextNode(line));
                binding.AppendChild(text);
            }
            visual.AppendChild(binding);
            toast.AppendChild(visual);
            var audio = doc.CreateElement("audio");
            audio.SetAttribute("src", "ms-winsoundevent:Notification.Default");
            toast.AppendChild(audio);
            doc.AppendChild(toast);

            var aumid = AppUserModelId();
            var notifier = aumid == null
                ? ToastNotificationManager.CreateToastNotifier()
                : ToastNotificationManager.CreateToastNotifier(aumid);
            notifier.Show(new ToastNotification(doc));
        }

        /// <summary>
        /// Uninstall hook of the Setup.exe install: clears the alerts in the Notification Center and removes the
        /// registration. The Store package is cleaned up by Windows.
        /// </summary>
        public static void Uninstall()
        {
            if (PackagedAppInfo.IsPackaged) return;
            var aumid = AppUserModelId();
            if (aumid == null) { LogService.Warning("Toast registration not removed: no app ID"); return; }

            Step("clear the notification history", () => ToastNotificationManager.History.Clear(aumid));
            Step("remove the app ID", () => Registry.CurrentUser.DeleteSubKeyTree(AppIdKey(aumid), throwOnMissingSubKey: false));
            Step("remove the COM class", () => Registry.CurrentUser.DeleteSubKeyTree(ClassKey(GuidFromName(aumid)), throwOnMissingSubKey: false));
            Step("remove the icon folder", () =>
            {
                var folder = AppDataFolder(aumid);
                if (Directory.Exists(folder)) Directory.Delete(folder, recursive: true);
            });
        }

        private static void Step(string what, Action step)
        {
            try { step(); }
            catch (Exception ex) { LogService.Warning($"Toast registration: could not {what}: {ex.Message}"); }
        }

        // ---- identity -------------------------------------------------------------------------------------------

        [DllImport("shell32.dll")]
        private static extern int GetCurrentProcessExplicitAppUserModelID([MarshalAs(UnmanagedType.LPWStr)] out string appId);

        private static string? ExplicitAppId()
            => GetCurrentProcessExplicitAppUserModelID(out var id) == 0 && !string.IsNullOrEmpty(id) ? id : null;

        /// <summary>The app ID for toasts, as the old library made it: too long hashed, backslashes replaced.</summary>
        private static string? AppUserModelId()
        {
            if (_aumid != null || PackagedAppInfo.IsPackaged) return _aumid;
            var id = ExplicitAppId();
            if (id == null) return null;
            if (id.Length > AppIdMaxLength)
                id = string.Concat(SHA1.HashData(Encoding.UTF8.GetBytes(id)).Select(b => b.ToString("X2")));
            else if (id.Contains('\\'))
                id = id.Replace('\\', '/');
            return _aumid = id;
        }

        /// <summary>
        /// The class ID made from the app ID: the bytes of a name shorter than 16, else the first 16 bytes of its
        /// SHA-1 hash, written as hex in order (not as the byte-swapped Guid constructor would).
        /// </summary>
        public static string GuidFromName(string name)
        {
            var buf = Encoding.UTF8.GetBytes(name);
            var g = new byte[16];
            if (buf.Length < 16) Array.Copy(buf, g, buf.Length);
            else Array.Copy(SHA1.HashData(buf), g, 16);
            return $"{g[0]:X2}{g[1]:X2}{g[2]:X2}{g[3]:X2}-{g[4]:X2}{g[5]:X2}-{g[6]:X2}{g[7]:X2}-{g[8]:X2}{g[9]:X2}-{g[10]:X2}{g[11]:X2}{g[12]:X2}{g[13]:X2}{g[14]:X2}{g[15]:X2}";
        }

        // ---- registry (Setup.exe install) -------------------------------------------------------------------------

        private static string AppIdKey(string aumid) => @"Software\Classes\AppUserModelId\" + aumid;
        private static string ClassKey(string clsid) => $@"Software\Classes\CLSID\{{{clsid}}}";

        private static string AppDataFolder(string aumid)
        {
            var name = aumid.Contains('\\') || aumid.Contains('/') ? GuidFromName(aumid) : aumid;
            return Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                "ToastNotificationManagerCompat", "Apps", name);
        }

        private static void RegisterApp(string aumid, string clsid)
        {
            var exe = Environment.ProcessPath ?? throw new InvalidOperationException("No path of the running exe");

            using (var key = Registry.CurrentUser.CreateSubKey(AppIdKey(aumid)))
            {
                key.SetValue("DisplayName", Assembly.GetEntryAssembly()?.GetCustomAttribute<AssemblyTitleAttribute>()?.Title
                                            ?? Path.GetFileNameWithoutExtension(exe));
                var icon = SaveIcon(aumid, exe);
                if (icon != null) key.SetValue("IconUri", icon);
                else if (key.GetValue("IconUri") != null) key.DeleteValue("IconUri");
                key.SetValue("IconBackgroundColor", "FFDDDDDD");
                key.SetValue("CustomActivator", "{" + clsid + "}");
            }

            // Windows starts this exe, with the argument, when a click arrives and Pulse is not running.
            using var server = Registry.CurrentUser.CreateSubKey(ClassKey(clsid) + @"\LocalServer32");
            server.SetValue(null, $"\"{exe}\" {ActivatedArgument}");
        }

        private static string? SaveIcon(string aumid, string exe)
        {
            try
            {
                var path = Path.Combine(AppDataFolder(aumid), "Icon.png");
                Directory.CreateDirectory(Path.GetDirectoryName(path)!);
                using var icon = Icon.ExtractIcon(exe, 0, 48) ?? Icon.ExtractAssociatedIcon(exe)
                                 ?? throw new InvalidOperationException("No icon in the exe");
                using var bmp = icon.ToBitmap();
                bmp.Save(path, ImageFormat.Png);
                return path;
            }
            catch (Exception ex)
            {
                LogService.Warning($"Toast icon not saved: {ex.Message}");
                return null;
            }
        }

        // ---- COM ------------------------------------------------------------------------------------------------

        private const uint ClsctxLocalServer = 4;
        private const uint RegclsMultipleUse = 1;

        [DllImport("ole32.dll")]
        private static extern int CoRegisterClassObject(
            [MarshalAs(UnmanagedType.LPStruct)] Guid rclsid,
            [MarshalAs(UnmanagedType.IUnknown)] object pUnk,
            uint dwClsContext, uint flags, out uint lpdwRegister);

        [ComImport, Guid("53E31837-6600-4A81-9395-75CFFE746F94"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        private interface INotificationActivationCallback
        {
            void Activate(
                [In, MarshalAs(UnmanagedType.LPWStr)] string appUserModelId,
                [In, MarshalAs(UnmanagedType.LPWStr)] string invokedArgs,
                IntPtr data,        // user input of the toast: Pulse's toasts have none
                [In, MarshalAs(UnmanagedType.U4)] uint dataCount);
        }

        [ComImport, Guid("00000001-0000-0000-C000-000000000046"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        private interface IClassFactory
        {
            [PreserveSig] int CreateInstance(IntPtr outer, ref Guid riid, out IntPtr instance);
            [PreserveSig] int LockServer(bool @lock);
        }

        [ComVisible(true), ClassInterface(ClassInterfaceType.None)]
        private sealed class ToastActivator : INotificationActivationCallback
        {
            public void Activate(string appUserModelId, string invokedArgs, IntPtr data, uint dataCount)
            {
                try
                {
                    var action = ToastLaunchArguments.Find(invokedArgs, NotificationRouting.ArgumentName);
                    LogService.Info($"Toast click: action '{action}'");
                    _onClick?.Invoke(action);
                }
                catch (Exception ex)
                {
                    LogService.Error("Toast click failed", ex);
                    throw;
                }
            }
        }

        [ComVisible(true), ClassInterface(ClassInterfaceType.None)]
        private sealed class ActivatorClassFactory : IClassFactory
        {
            private const int ClassENoAggregation = unchecked((int)0x80040110);

            public int CreateInstance(IntPtr outer, ref Guid riid, out IntPtr instance)
            {
                instance = IntPtr.Zero;
                if (outer != IntPtr.Zero) return ClassENoAggregation;
                var unknown = Marshal.GetIUnknownForObject(new ToastActivator());
                try { return Marshal.QueryInterface(unknown, in riid, out instance); }
                finally { Marshal.Release(unknown); }
            }

            public int LockServer(bool @lock) => 0;
        }
    }
}
