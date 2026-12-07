using System;
using System.Threading;
using System.Threading.Tasks;

namespace digital_wellbeing_app.Services
{
    /// <summary>How Pulse updates itself. The user picks one in Settings > About.</summary>
    public enum UpdateMode
    {
        /// <summary>Download in the background, install when Pulse next quits, then say what was installed.</summary>
        Automatic,
        /// <summary>Download in the background, then notify and wait for "Restart now". The default.</summary>
        DownloadAndAsk,
        /// <summary>No background checks. Only the "Check for updates" button looks.</summary>
        Manual,
    }

    /// <summary>The rule for when a background update check runs.</summary>
    public static class UpdateSchedule
    {
        public static readonly TimeSpan FirstCheckDelay = TimeSpan.FromSeconds(60);
        public static readonly TimeSpan Interval = TimeSpan.FromHours(24);

        /// <param name="sinceStart">Time since Pulse started.</param>
        /// <param name="sinceLastCheck">Time since the last check in this run, or null if there was none yet.</param>
        public static bool IsCheckDue(UpdateMode mode, TimeSpan sinceStart, TimeSpan? sinceLastCheck)
        {
            if (mode == UpdateMode.Manual) return false;
            return sinceLastCheck is { } last ? last >= Interval : sinceStart >= FirstCheckDelay;
        }
    }

    /// <summary>
    /// Checks for updates in the background (also after a sign-in start) and downloads them.
    /// It never shows a dialog: it calls <c>onReady</c> (mode "Download and ask me") or
    /// <c>onInstalled</c> (mode "Install automatically", once the new version has started), and the
    /// caller shows the Windows notification.
    /// </summary>
    public sealed class UpdateBackground : IDisposable
    {
        private static readonly TimeSpan Tick = TimeSpan.FromMinutes(1);
        private readonly Action<string> _onReady;
        private readonly Action<string> _onInstalled;
        private readonly System.Diagnostics.Stopwatch _sinceStart = System.Diagnostics.Stopwatch.StartNew();
        private readonly System.Diagnostics.Stopwatch _sinceCheck = new();
        private Timer? _timer;
        private int _busy;
        private bool _installedReported;

        public UpdateBackground(Action<string> onReady, Action<string> onInstalled)
        {
            _onReady = onReady;
            _onInstalled = onInstalled;
        }

        public void Start() => _timer = new Timer(_ => _ = RunAsync(), null, Tick, Tick);

        private async Task RunAsync()
        {
            if (Interlocked.Exchange(ref _busy, 1) == 1) return;
            try
            {
                var settings = new SettingsService();
                var mode = settings.LoadUpdateMode();
                TimeSpan? sinceCheck = _sinceCheck.IsRunning ? _sinceCheck.Elapsed : null;
                if (!UpdateSchedule.IsCheckDue(mode, _sinceStart.Elapsed, sinceCheck)) return;
                _sinceCheck.Restart();

                var service = new UpdateService();
                if (!service.IsAvailable) return;

                ReportInstalledOnce(service, settings);

                var update = await service.CheckForUpdatesAsync();
                if (update == null) return;
                var version = update.TargetFullRelease.Version.ToString();

                if (!await service.DownloadAsync(update)) return;
                LogService.Info($"Update {version} downloaded in the background ({mode})");

                if (mode == UpdateMode.Automatic)
                    settings.SaveAutoInstallVersion(version);
                else if (settings.LoadLastNotifiedUpdateVersion() != version)
                {
                    settings.SaveLastNotifiedUpdateVersion(version);
                    _onReady(version);
                }
            }
            catch (Exception ex)
            {
                LogService.Warning($"Background update check failed: {ex.Message}");
            }
            finally
            {
                Interlocked.Exchange(ref _busy, 0);
            }
        }

        /// <summary>After an automatic install, the new Pulse says what it installed (once).</summary>
        private void ReportInstalledOnce(UpdateService service, SettingsService settings)
        {
            if (_installedReported) return;
            _installedReported = true;
            var installed = settings.LoadAutoInstallVersion();
            if (installed.Length == 0 || installed != service.CurrentVersion) return;
            settings.SaveAutoInstallVersion(string.Empty);
            _onInstalled(installed);
        }

        public void Dispose() => _timer?.Dispose();
    }
}
