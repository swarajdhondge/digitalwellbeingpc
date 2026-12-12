using System;
using System.IO;
using Microsoft.Win32;

namespace digital_wellbeing_app.Services
{
    /// <summary>
    /// One-time, idempotent migrations from the legacy "Digital Wellbeing" identity
    /// to the "Pulse" identity. Runs at startup BEFORE any service touches the data
    /// folder, so updates/reinstalls keep all existing history, logs, and settings.
    /// Never throws — a failed migration must not block app startup.
    /// </summary>
    public static class DataMigrationService
    {
        private const string OldFolderName = "Digital Wellbeing";
        public const string FolderName = "Pulse";
        private const string DbFileName = "digital_wellbeing.db";

        private const string RunKey = @"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";
        private const string OldRunValue = "Digital Wellbeing";
        private const string NewRunValue = "Pulse";

        /// <summary>
        /// What the data folder move did, for the log. The folder is not touched before the move, and
        /// LogService writes into it, so App logs this once the log is open. Null when there was nothing to say.
        /// </summary>
        public static string? FolderMoveResult { get; private set; }

        public static void RunMigrations()
        {
            // A test or support run that points the data folder somewhere else has nothing to move.
            if (string.IsNullOrWhiteSpace(Environment.GetEnvironmentVariable("PULSE_DATA_DIR")))
            {
                FolderMoveResult = MigrateDataFolder(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData));
            }
            try { MigrateStartupEntry(); } catch { /* never crash startup */ }
        }

        /// <summary>
        /// Move the data folder of versions before 2.1.0 (%LocalAppData%\Digital Wellbeing) to
        /// %LocalAppData%\Pulse (DB + logs + settings). Runs from Main before the first window, because
        /// SettingsService, DatabaseService and LogService each create the new folder when they first run.
        /// - New folder missing: move the whole folder.
        /// - New folder exists without a database: move the files of the old folder into it, never
        ///   overwriting a file that is already there.
        /// - Both folders hold a database: change nothing and say so.
        /// Never deletes data and never throws; the returned text (or null) is for the log.
        /// </summary>
        public static string? MigrateDataFolder(string localAppData)
        {
            try
            {
                var oldPath = Path.Combine(localAppData, OldFolderName);
                var newPath = Path.Combine(localAppData, FolderName);
                if (!Directory.Exists(oldPath)) return null;  // nothing to migrate (brand-new user)

                if (!Directory.Exists(newPath))
                {
                    Directory.Move(oldPath, newPath);        // same-volume move: fast, preserves everything
                    return $"Data folder moved from '{OldFolderName}' to '{FolderName}'";
                }

                var oldDb = Path.Combine(oldPath, DbFileName);
                var newDb = Path.Combine(newPath, DbFileName);
                if (!File.Exists(oldDb)) return null;
                if (File.Exists(newDb))
                    return $"Data folders '{OldFolderName}' and '{FolderName}' both hold a database ({new FileInfo(oldDb).Length} and {new FileInfo(newDb).Length} bytes); nothing moved";

                int moved = 0, kept = 0;
                foreach (var file in Directory.GetFiles(oldPath, "*", SearchOption.AllDirectories))
                {
                    var target = Path.Combine(newPath, Path.GetRelativePath(oldPath, file));
                    if (File.Exists(target)) { kept++; continue; }
                    Directory.CreateDirectory(Path.GetDirectoryName(target)!);
                    File.Move(file, target);
                    moved++;
                }
                return $"Data folder '{FolderName}' had no database: moved {moved} file(s) from '{OldFolderName}', left {kept} that already existed there";
            }
            catch (Exception ex)
            {
                return $"Data folder move failed: {ex.GetType().Name}: {ex.Message}";
            }
        }

        /// <summary>
        /// Carry the "run at login" registry entry over to the new name and remove the old one,
        /// so users who enabled autostart aren't left with a stale/duplicate entry.
        /// </summary>
        private static void MigrateStartupEntry()
        {
            using var key = Registry.CurrentUser.OpenSubKey(RunKey, writable: true);
            if (key == null) return;

            if (key.GetValue(OldRunValue) is not string oldCommand) return; // autostart wasn't enabled
            if (key.GetValue(NewRunValue) == null) key.SetValue(NewRunValue, oldCommand);
            key.DeleteValue(OldRunValue, throwOnMissingValue: false);
        }
    }
}
