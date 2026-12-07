using System.IO;
using System.Security.AccessControl;
using System.Security.Principal;

namespace digital_wellbeing_app.Services
{
    public class SettingsService
    {
        private const string FolderName = "Pulse";
        private const string FileName = "settings.json";
        private readonly string _path;
        private readonly System.Collections.Generic.Dictionary<string, object> _values;
        private static bool _aclApplied = false;

        /// <summary>
        /// Optional override for the settings folder. Used by the test suite to isolate tests from
        /// the user's real settings.json; null in normal operation.
        /// </summary>
        public static string? FolderOverride;

        private static string ResolveFolder()
            => FolderOverride
               ?? System.Environment.GetEnvironmentVariable("PULSE_DATA_DIR")
               ?? System.IO.Path.Combine(
                   System.Environment.GetFolderPath(System.Environment.SpecialFolder.LocalApplicationData),
                   FolderName);

        public SettingsService()
        {
            var folder = ResolveFolder();

            bool created = !System.IO.Directory.Exists(folder);
            System.IO.Directory.CreateDirectory(folder);

            // Restrict directory ACL on first creation
            if (created && !_aclApplied)
            {
                RestrictDirectoryToCurrentUser(folder);
                _aclApplied = true;
            }

            _path = System.IO.Path.Combine(folder, FileName);
            _values = LoadFromFile(_path);

            // If primary file was corrupt/missing, try backup
            if (_values.Count == 0 && System.IO.File.Exists(_path + ".bak"))
            {
                _values = LoadFromFile(_path + ".bak");
                if (_values.Count > 0)
                {
                    System.Diagnostics.Debug.WriteLine("[Settings] Recovered from backup file");
                }
            }
        }

        private static System.Collections.Generic.Dictionary<string, object> LoadFromFile(string path)
        {
            if (!System.IO.File.Exists(path))
                return new System.Collections.Generic.Dictionary<string, object>();

            try
            {
                var json = System.IO.File.ReadAllText(path);
                return System.Text.Json.JsonSerializer
                    .Deserialize<System.Collections.Generic.Dictionary<string, object>>(json)
                    ?? new System.Collections.Generic.Dictionary<string, object>();
            }
            catch
            {
                return new System.Collections.Generic.Dictionary<string, object>();
            }
        }

        private void SaveToDisk()
        {
            try
            {
                // Create backup of current file before writing
                if (System.IO.File.Exists(_path))
                {
                    System.IO.File.Copy(_path, _path + ".bak", overwrite: true);
                }

                var json = System.Text.Json.JsonSerializer.Serialize(_values);
                System.IO.File.WriteAllText(_path, json);
            }
            catch (Exception ex)
            {
                System.Diagnostics.Debug.WriteLine($"[Settings] SaveToDisk error: {ex.Message}");
            }
        }

        // --- Theme persistence ---
        public ViewModels.AppTheme LoadTheme()
        {
            if (_values.TryGetValue("Theme", out var val)
                && val is System.Text.Json.JsonElement je
                && je.ValueKind == System.Text.Json.JsonValueKind.String
                && System.Enum.TryParse<ViewModels.AppTheme>(je.GetString(), out var mode))
            {
                return mode;
            }
            return ViewModels.AppTheme.Dark;
        }

        public void SaveTheme(ViewModels.AppTheme mode)
        {
            _values["Theme"] = mode.ToString();
            SaveToDisk();
        }

        // --- Launch-at-startup persistence ---
        public bool LoadLaunchAtStartup()
        {
            if (_values.TryGetValue("LaunchAtStartup", out var val) && val is bool b)
                return b;
            return false;
        }

        public void SaveLaunchAtStartup(bool enabled)
        {
            _values["LaunchAtStartup"] = enabled;
            SaveToDisk();
        }

        // --- Close-to-tray persistence ---
        /// <summary>
        /// Whether closing the window keeps Pulse running in the tray (so tracking continues)
        /// instead of quitting. Default true — like Discord/Teams/Telegram, and so screen-time
        /// tracking never silently stops when the window is closed. Quit via the tray's Exit item.
        /// </summary>
        public bool LoadCloseToTray() => LoadBoolSetting("CloseToTray", true);

        public void SaveCloseToTray(bool enabled)
        {
            _values["CloseToTray"] = enabled;
            SaveToDisk();
        }

        /// <summary>
        /// Whether the one-time "Pulse is still running in the tray" hint balloon has been shown.
        /// Ensures the heads-up appears only on the first close-to-tray.
        /// </summary>
        public bool LoadCloseToTrayHintShown() => LoadBoolSetting("CloseToTrayHintShown", false);

        public void SaveCloseToTrayHintShown(bool shown)
        {
            _values["CloseToTrayHintShown"] = shown;
            SaveToDisk();
        }

        // --- Windows Focus integration persistence ---
        /// <summary>
        /// Whether an OS-level Windows Focus session (Settings > Focus) automatically starts a
        /// Pulse focus session. Default true (opt-out, not opt-in) - a natural companion to a
        /// feature the user already turned on at the OS level.
        /// </summary>
        public bool LoadWindowsFocusIntegrationEnabled() => LoadBoolSetting("WindowsFocusIntegrationEnabled", true);

        public void SaveWindowsFocusIntegrationEnabled(bool enabled)
        {
            _values["WindowsFocusIntegrationEnabled"] = enabled;
            SaveToDisk();
        }

        // --- Hearing: device-type override persistence ---
        /// <summary>
        /// Manual override for SoundMonitoringService.IdentifyDeviceType's friendly-name guess.
        /// Null/empty means auto-detect (the default). One of "Headphones"/"Earphones"/
        /// "Headsets"/"Speakers" when the user has explicitly picked one in Settings.
        /// </summary>
        public string? LoadDeviceTypeOverride()
        {
            if (_values.TryGetValue("HearingDeviceTypeOverride", out var val))
            {
                var str = val is System.Text.Json.JsonElement je ? je.GetString() : val as string;
                return string.IsNullOrEmpty(str) ? null : str;
            }
            return null;
        }

        public void SaveDeviceTypeOverride(string? deviceType)
        {
            _values["HearingDeviceTypeOverride"] = deviceType ?? string.Empty;
            SaveToDisk();
        }

        /// <summary>Whether Pulse alerts the user about loud listening. Default on.</summary>
        public bool LoadHearingAlertsEnabled() => LoadBoolSetting("HearingAlertsEnabled", true);

        public void SaveHearingAlertsEnabled(bool enabled)
        {
            _values["HearingAlertsEnabled"] = enabled;
            SaveToDisk();
        }

        // --- Language ---
        /// <summary>UI language tag such as "zh-Hans"; empty means follow the Windows display language.</summary>
        public string LoadLanguage()
            => _values.TryGetValue("Language", out var val)
                ? (val is System.Text.Json.JsonElement je ? je.GetString() : val as string) ?? string.Empty
                : string.Empty;

        public void SaveLanguage(string languageTag)
        {
            _values["Language"] = languageTag;
            SaveToDisk();
        }

        // --- Updates ---
        /// <summary>How Pulse updates itself. Default: download in the background, then ask.</summary>
        public Models.UpdateMode LoadUpdateMode() => ParseUpdateMode(ReadString(_values, "UpdateMode"));

        private static Models.UpdateMode ParseUpdateMode(string? name)
            => name != null
               && System.Enum.TryParse<Models.UpdateMode>(name, out var mode)
               && System.Enum.IsDefined(mode)
                ? mode
                : Models.UpdateMode.DownloadAndAsk;

        /// <summary>
        /// The update mode, read straight from settings.json without creating the folder or the file.
        /// For start-up code that runs before anything else (the Velopack install and uninstall hooks too).
        /// A missing or corrupt file gives the default mode.
        /// </summary>
        public static Models.UpdateMode PeekUpdateMode()
        {
            try
            {
                var path = System.IO.Path.Combine(ResolveFolder(), FileName);
                return System.IO.File.Exists(path)
                    ? ParseUpdateMode(ReadString(LoadFromFile(path), "UpdateMode"))
                    : Models.UpdateMode.DownloadAndAsk;
            }
            catch
            {
                return Models.UpdateMode.DownloadAndAsk;
            }
        }

        public void SaveUpdateMode(Models.UpdateMode mode)
        {
            _values["UpdateMode"] = mode.ToString();
            SaveToDisk();
        }

        /// <summary>The version the user was last told is ready, so each version gets one notification.</summary>
        public string LoadLastNotifiedUpdateVersion() => LoadStringSetting("LastNotifiedUpdateVersion") ?? string.Empty;

        public void SaveLastNotifiedUpdateVersion(string version)
        {
            _values["LastNotifiedUpdateVersion"] = version;
            SaveToDisk();
        }

        /// <summary>The version "Install automatically" downloaded and will install on quit; empty if none.</summary>
        public string LoadAutoInstallVersion() => LoadStringSetting("AutoInstallVersion") ?? string.Empty;

        public void SaveAutoInstallVersion(string version)
        {
            _values["AutoInstallVersion"] = version;
            SaveToDisk();
        }

        private string? LoadStringSetting(string key) => ReadString(_values, key);

        private static string? ReadString(System.Collections.Generic.Dictionary<string, object> values, string key)
            => values.TryGetValue(key, out var val)
                ? (val is System.Text.Json.JsonElement je && je.ValueKind == System.Text.Json.JsonValueKind.String
                    ? je.GetString() : val as string)
                : null;

        // --- Website tracking persistence ---
        /// <summary>
        /// Whether Pulse reads browser address bars to log hostname-level website usage. Default
        /// **false** (opt-in, not opt-out) - unlike app tracking this reads what sites the user
        /// visits, a materially more sensitive category of data, so it stays off until explicitly
        /// turned on in Settings.
        /// </summary>
        public bool LoadWebsiteTrackingEnabled() => LoadBoolSetting("WebsiteTrackingEnabled", false);

        public void SaveWebsiteTrackingEnabled(bool enabled)
        {
            _values["WebsiteTrackingEnabled"] = enabled;
            SaveToDisk();
        }

        // --- Harmful threshold persistence ---
        public double LoadHarmfulThreshold()
        {
            if (_values.TryGetValue("HarmfulThreshold", out var val))
            {
                if (val is double d)
                    return d;
                if (val is System.Text.Json.JsonElement je && je.TryGetDouble(out var dVal))
                    return dVal;
            }
            return 75.0; // Default recommended threshold
        }

        public void SaveHarmfulThreshold(double dB)
        {
            _values["HarmfulThreshold"] = dB;
            SaveToDisk();
        }

        // --- Break reminder persistence ---
        public bool LoadBreakReminderEnabled()
        {
            if (_values.TryGetValue(Models.BreakReminderKeys.IsEnabled, out var val))
            {
                if (val is bool b)
                    return b;
                if (val is System.Text.Json.JsonElement je && je.ValueKind == System.Text.Json.JsonValueKind.True)
                    return true;
                if (val is System.Text.Json.JsonElement je2 && je2.ValueKind == System.Text.Json.JsonValueKind.False)
                    return false;
            }
            return false;
        }

        public void SaveBreakReminderEnabled(bool enabled)
        {
            _values[Models.BreakReminderKeys.IsEnabled] = enabled;
            SaveToDisk();
        }

        public int LoadBreakReminderInterval()
        {
            if (_values.TryGetValue(Models.BreakReminderKeys.IntervalMinutes, out var val))
            {
                if (val is int i)
                    return i;
                if (val is System.Text.Json.JsonElement je && je.TryGetInt32(out var intVal))
                    return intVal;
            }
            return 20; // Default: 20 minutes
        }

        public void SaveBreakReminderInterval(int minutes)
        {
            _values[Models.BreakReminderKeys.IntervalMinutes] = minutes;
            SaveToDisk();
        }

        public bool LoadBreakReminderSound()
        {
            if (_values.TryGetValue(Models.BreakReminderKeys.SoundEnabled, out var val))
            {
                if (val is bool b)
                    return b;
                if (val is System.Text.Json.JsonElement je && je.ValueKind == System.Text.Json.JsonValueKind.True)
                    return true;
                if (val is System.Text.Json.JsonElement je2 && je2.ValueKind == System.Text.Json.JsonValueKind.False)
                    return false;
            }
            return true; // Default: sound enabled
        }

        public void SaveBreakReminderSound(bool enabled)
        {
            _values[Models.BreakReminderKeys.SoundEnabled] = enabled;
            SaveToDisk();
        }

        internal System.Collections.Generic.Dictionary<string, object> GetAllSettings()
        {
            return new System.Collections.Generic.Dictionary<string, object>(_values);
        }

        internal bool LoadBoolSetting(string key, bool defaultValue)
        {
            try
            {
                if (_values.TryGetValue(key, out var value))
                {
                    if (value is bool b) return b;
                    if (value is System.Text.Json.JsonElement je)
                    {
                        if (je.ValueKind == System.Text.Json.JsonValueKind.True) return true;
                        if (je.ValueKind == System.Text.Json.JsonValueKind.False) return false;
                    }
                }
            }
            catch { }
            return defaultValue;
        }

        internal int LoadIntSetting(string key, int defaultValue)
        {
            try
            {
                if (_values.TryGetValue(key, out var value))
                {
                    if (value is int i) return i;
                    if (value is System.Text.Json.JsonElement je && je.TryGetInt32(out var intVal))
                        return intVal;
                }
            }
            catch { }
            return defaultValue;
        }

        internal double LoadDoubleSetting(string key, double defaultValue)
        {
            try
            {
                if (_values.TryGetValue(key, out var value))
                {
                    if (value is double d) return d;
                    if (value is System.Text.Json.JsonElement je && je.TryGetDouble(out var dVal))
                        return dVal;
                }
            }
            catch { }
            return defaultValue;
        }

        // --- Focus Session persistence ---
        public Models.FocusEnforcementLevel LoadFocusEnforcementLevel()
        {
            if (_values.TryGetValue(Models.FocusSessionKeys.EnforcementLevel, out var val))
            {
                if (val is int i)
                    return (Models.FocusEnforcementLevel)i;
                if (val is System.Text.Json.JsonElement je && je.TryGetInt32(out var intVal))
                    return (Models.FocusEnforcementLevel)intVal;
            }
            return Models.FocusEnforcementLevel.Warn; // Default: Warn
        }

        public void SaveFocusEnforcementLevel(Models.FocusEnforcementLevel level)
        {
            _values[Models.FocusSessionKeys.EnforcementLevel] = (int)level;
            SaveToDisk();
        }

        public int LoadFocusDefaultDuration()
        {
            if (_values.TryGetValue(Models.FocusSessionKeys.DefaultDurationMinutes, out var val))
            {
                if (val is int i)
                    return i;
                if (val is System.Text.Json.JsonElement je && je.TryGetInt32(out var intVal))
                    return intVal;
            }
            return 25; // Default: 25 minutes (Pomodoro)
        }

        public void SaveFocusDefaultDuration(int minutes)
        {
            _values[Models.FocusSessionKeys.DefaultDurationMinutes] = minutes;
            SaveToDisk();
        }

        public bool LoadFocusBlockEntertainment()
        {
            if (_values.TryGetValue(Models.FocusSessionKeys.BlockEntertainment, out var val))
            {
                if (val is bool b)
                    return b;
                if (val is System.Text.Json.JsonElement je && je.ValueKind == System.Text.Json.JsonValueKind.True)
                    return true;
                if (val is System.Text.Json.JsonElement je2 && je2.ValueKind == System.Text.Json.JsonValueKind.False)
                    return false;
            }
            return true; // Default: block entertainment apps
        }

        public void SaveFocusBlockEntertainment(bool block)
        {
            _values[Models.FocusSessionKeys.BlockEntertainment] = block;
            SaveToDisk();
        }

        public bool LoadFocusAllowWorkApps()
        {
            if (_values.TryGetValue(Models.FocusSessionKeys.AllowWorkApps, out var val))
            {
                if (val is bool b)
                    return b;
                if (val is System.Text.Json.JsonElement je && je.ValueKind == System.Text.Json.JsonValueKind.True)
                    return true;
                if (val is System.Text.Json.JsonElement je2 && je2.ValueKind == System.Text.Json.JsonValueKind.False)
                    return false;
            }
            return true; // Default: allow work apps
        }

        public void SaveFocusAllowWorkApps(bool allow)
        {
            _values[Models.FocusSessionKeys.AllowWorkApps] = allow;
            SaveToDisk();
        }

        public bool LoadFocusSoundOnComplete()
        {
            if (_values.TryGetValue("Focus_SoundOnComplete", out var val))
            {
                if (val is bool b)
                    return b;
                if (val is System.Text.Json.JsonElement je && je.ValueKind == System.Text.Json.JsonValueKind.True)
                    return true;
                if (val is System.Text.Json.JsonElement je2 && je2.ValueKind == System.Text.Json.JsonValueKind.False)
                    return false;
            }
            return true; // Default: play sound on complete
        }

        public void SaveFocusSoundOnComplete(bool sound)
        {
            _values["Focus_SoundOnComplete"] = sound;
            SaveToDisk();
        }

        // --- First-run flag ---
        public bool LoadFirstRunCompleted()
        {
            if (_values.TryGetValue("FirstRunCompleted", out var val))
            {
                if (val is bool b) return b;
                if (val is System.Text.Json.JsonElement je && je.ValueKind == System.Text.Json.JsonValueKind.True)
                    return true;
            }
            return false;
        }

        public void SaveFirstRunCompleted(bool completed)
        {
            _values["FirstRunCompleted"] = completed;
            SaveToDisk();
        }

        // --- Data retention ---
        /// <summary>How many months of usage history to keep. 0 = keep forever. Default 12.</summary>
        public int LoadRetentionMonths() => LoadIntSetting("RetentionMonths", 12);

        public void SaveRetentionMonths(int months)
        {
            _values["RetentionMonths"] = months;
            SaveToDisk();
        }

        /// <summary>DateOnly.DayNumber of the last day the retention purge ran (0 = never).</summary>
        public int LoadLastRetentionPurgeDay() => LoadIntSetting("LastRetentionPurgeDay", 0);

        public void SaveLastRetentionPurgeDay(int dayNumber)
        {
            _values["LastRetentionPurgeDay"] = dayNumber;
            SaveToDisk();
        }

        // --- Wind Down persistence ---
        public bool LoadWindDownEnabled()
        {
            if (_values.TryGetValue(Models.WindDownKeys.IsEnabled, out var val))
            {
                if (val is bool b)
                    return b;
                if (val is System.Text.Json.JsonElement je && je.ValueKind == System.Text.Json.JsonValueKind.True)
                    return true;
                if (val is System.Text.Json.JsonElement je2 && je2.ValueKind == System.Text.Json.JsonValueKind.False)
                    return false;
            }
            return false;
        }

        public void SaveWindDownEnabled(bool enabled)
        {
            _values[Models.WindDownKeys.IsEnabled] = enabled;
            SaveToDisk();
        }

        public int LoadWindDownStartHour()
        {
            if (_values.TryGetValue(Models.WindDownKeys.StartHour, out var val))
            {
                if (val is int i)
                    return i;
                if (val is System.Text.Json.JsonElement je && je.TryGetInt32(out var intVal))
                    return intVal;
            }
            return 21; // Default: 9 PM
        }

        public int LoadWindDownStartMinute()
        {
            if (_values.TryGetValue(Models.WindDownKeys.StartMinute, out var val))
            {
                if (val is int i)
                    return i;
                if (val is System.Text.Json.JsonElement je && je.TryGetInt32(out var intVal))
                    return intVal;
            }
            return 0;
        }

        public void SaveWindDownStartTime(int hour, int minute)
        {
            _values[Models.WindDownKeys.StartHour] = hour;
            _values[Models.WindDownKeys.StartMinute] = minute;
            SaveToDisk();
        }

        public int LoadWindDownEndHour()
        {
            if (_values.TryGetValue(Models.WindDownKeys.EndHour, out var val))
            {
                if (val is int i)
                    return i;
                if (val is System.Text.Json.JsonElement je && je.TryGetInt32(out var intVal))
                    return intVal;
            }
            return 7; // Default: 7 AM
        }

        public int LoadWindDownEndMinute()
        {
            if (_values.TryGetValue(Models.WindDownKeys.EndMinute, out var val))
            {
                if (val is int i)
                    return i;
                if (val is System.Text.Json.JsonElement je && je.TryGetInt32(out var intVal))
                    return intVal;
            }
            return 0;
        }

        public void SaveWindDownEndTime(int hour, int minute)
        {
            _values[Models.WindDownKeys.EndHour] = hour;
            _values[Models.WindDownKeys.EndMinute] = minute;
            SaveToDisk();
        }

        public bool LoadWindDownShowNotification()
        {
            if (_values.TryGetValue(Models.WindDownKeys.ShowNotification, out var val))
            {
                if (val is bool b)
                    return b;
                if (val is System.Text.Json.JsonElement je && je.ValueKind == System.Text.Json.JsonValueKind.True)
                    return true;
                if (val is System.Text.Json.JsonElement je2 && je2.ValueKind == System.Text.Json.JsonValueKind.False)
                    return false;
            }
            return true; // Default: show notification
        }

        public void SaveWindDownShowNotification(bool show)
        {
            _values[Models.WindDownKeys.ShowNotification] = show;
            SaveToDisk();
        }

        public bool LoadWindDownShowVisualCue()
        {
            if (_values.TryGetValue(Models.WindDownKeys.ShowVisualCue, out var val))
            {
                if (val is bool b)
                    return b;
                if (val is System.Text.Json.JsonElement je && je.ValueKind == System.Text.Json.JsonValueKind.True)
                    return true;
                if (val is System.Text.Json.JsonElement je2 && je2.ValueKind == System.Text.Json.JsonValueKind.False)
                    return false;
            }
            return true; // Default: show visual cue
        }

        public void SaveWindDownShowVisualCue(bool show)
        {
            _values[Models.WindDownKeys.ShowVisualCue] = show;
            SaveToDisk();
        }

        public int LoadWindDownVisualStyle()
        {
            if (_values.TryGetValue(Models.WindDownKeys.VisualStyle, out var val))
            {
                if (val is int i)
                    return i;
                if (val is System.Text.Json.JsonElement je && je.TryGetInt32(out var intVal))
                    return intVal;
            }
            return 0; // Default: Amber
        }

        public void SaveWindDownVisualStyle(int style)
        {
            _values[Models.WindDownKeys.VisualStyle] = style;
            SaveToDisk();
        }

        public double LoadWindDownVisualOpacity()
        {
            if (_values.TryGetValue(Models.WindDownKeys.VisualOpacity, out var val))
            {
                if (val is double d)
                    return d;
                if (val is System.Text.Json.JsonElement je && je.TryGetDouble(out var dVal))
                    return dVal;
            }
            return 0.3; // Default: 30% opacity
        }

        public void SaveWindDownVisualOpacity(double opacity)
        {
            _values[Models.WindDownKeys.VisualOpacity] = opacity;
            SaveToDisk();
        }

        // --- Window state persistence ---
        public void SaveWindowState(double left, double top, double width, double height, bool isMaximized)
        {
            _values["WindowLeft"] = left;
            _values["WindowTop"] = top;
            _values["WindowWidth"] = width;
            _values["WindowHeight"] = height;
            _values["WindowMaximized"] = isMaximized;
            SaveToDisk();
        }

        /// <summary>
        /// Load saved window position/size. Returns null if no saved state exists.
        /// </summary>
        public (double Left, double Top, double Width, double Height, bool IsMaximized)? LoadWindowState()
        {
            if (!_values.ContainsKey("WindowWidth"))
                return null;

            double GetDouble(string key, double fallback)
            {
                if (_values.TryGetValue(key, out var val))
                {
                    if (val is double d) return d;
                    if (val is System.Text.Json.JsonElement je && je.TryGetDouble(out var dVal)) return dVal;
                }
                return fallback;
            }

            bool GetBool(string key)
            {
                if (_values.TryGetValue(key, out var val))
                {
                    if (val is bool b) return b;
                    if (val is System.Text.Json.JsonElement je && je.ValueKind == System.Text.Json.JsonValueKind.True) return true;
                }
                return false;
            }

            return (
                GetDouble("WindowLeft", 100),
                GetDouble("WindowTop", 100),
                GetDouble("WindowWidth", 1100),
                GetDouble("WindowHeight", 750),
                GetBool("WindowMaximized")
            );
        }

        /// <summary>
        /// Restricts a directory's ACL to the current user only.
        /// </summary>
        private static void RestrictDirectoryToCurrentUser(string directoryPath)
        {
            try
            {
                var dirInfo = new System.IO.DirectoryInfo(directoryPath);
                var security = dirInfo.GetAccessControl();

                security.SetAccessRuleProtection(isProtected: true, preserveInheritance: false);

                foreach (System.Security.AccessControl.FileSystemAccessRule rule in
                    security.GetAccessRules(true, true, typeof(System.Security.Principal.SecurityIdentifier)))
                {
                    security.RemoveAccessRule(rule);
                }

                var currentUser = System.Security.Principal.WindowsIdentity.GetCurrent().User;
                if (currentUser != null)
                {
                    security.AddAccessRule(new System.Security.AccessControl.FileSystemAccessRule(
                        currentUser,
                        System.Security.AccessControl.FileSystemRights.FullControl,
                        System.Security.AccessControl.InheritanceFlags.ContainerInherit |
                        System.Security.AccessControl.InheritanceFlags.ObjectInherit,
                        System.Security.AccessControl.PropagationFlags.None,
                        System.Security.AccessControl.AccessControlType.Allow));
                }

                dirInfo.SetAccessControl(security);
            }
            catch (Exception ex)
            {
                System.Diagnostics.Debug.WriteLine($"[Settings] ACL restriction failed: {ex.Message}");
            }
        }
    }
}
