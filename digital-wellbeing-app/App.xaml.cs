// File: App.xaml.cs
using System.Threading;
using Microsoft.Win32;
using Velopack;
using LiveChartsCore;
using LiveChartsCore.SkiaSharpView;
using SkiaSharp;

namespace digital_wellbeing_app
{
    public partial class App : System.Windows.Application
    {
        [STAThread]
        private static void Main(string[] args)
        {
            // Velopack can fast-exit for install/update hooks, so it must run before WPF
            // initializes. Store/MSIX installations are updated by Microsoft Store instead.
            // The install/update/uninstall hooks keep `pulse` (installed next to this exe) on the
            // user's PATH.
            if (!Services.PackagedAppInfo.IsPackaged)
                VelopackApp.Build()
                    // Velopack installs a downloaded update at the next start by itself. Only "Install
                    // automatically" may do that; the other modes wait for the user. Read-only peek: it must not
                    // create the settings folder, because install and uninstall hooks run through here too.
                    .SetAutoApplyOnStartup(Services.UpdateSchedule.InstallsOnStart(Services.SettingsService.PeekUpdateMode()))
                    .OnAfterInstallFastCallback(_ => Services.CommandLinePath.Add(AppContext.BaseDirectory))
                    .OnAfterUpdateFastCallback(_ => Services.CommandLinePath.Add(AppContext.BaseDirectory))
                    .OnBeforeUninstallFastCallback(_ =>
                    {
                        Services.CommandLinePath.Remove(AppContext.BaseDirectory);
                        // Remove the toast registration (app ID and COM activator) from the user's registry.
                        Microsoft.Toolkit.Uwp.Notifications.ToastNotificationManagerCompat.Uninstall();
                    })
                    .Run();

            // Migrate the data folder of versions before 2.1.0 ("Digital Wellbeing") to "Pulse". It must run before
            // `new App()`: the field initializers of App already open settings and the database, which create the
            // new folder and would make the move skip. Hook starts have exited above.
            Services.DataMigrationService.RunMigrations();

            var app = new App();
            app.InitializeComponent();
            app.Run();
        }

        /// <summary>
        /// Configures LiveCharts2 global theme settings
        /// </summary>
        /// <summary>
        /// Skia draws chart labels with one typeface and no fallback, so pick one that covers the
        /// UI language's script (e.g. Microsoft YaHei for Chinese) instead of always Segoe UI.
        /// </summary>
        private static SKTypeface ChartTypeface()
        {
            var culture = System.Globalization.CultureInfo.CurrentUICulture;
            var sample = System.Linq.Enumerable.FirstOrDefault(culture.NativeName, c => c > '\u024F');
            return (sample == default ? null
                       : SKFontManager.Default.MatchCharacter("Segoe UI", SKFontStyle.Normal, new[] { culture.Name }, sample))
                   ?? SKFontManager.Default.MatchFamily("Segoe UI");
        }

        public static void ConfigureLiveChartsTheme(bool isDark)
        {
            // Define colors based on theme - matches our design tokens
            var textColor = isDark 
                ? SKColor.Parse("#94A3B8")   // Slate 400 (Text.Secondary)
                : SKColor.Parse("#64748B");  // Slate 500
                
            var accentPrimary = SKColor.Parse("#2DD4BF");    // Teal 400 (Accent.Primary)
            var statusSuccess = SKColor.Parse("#22C55E");    // Green 500
            var statusWarning = SKColor.Parse("#F59E0B");    // Amber 500
            var statusDanger = SKColor.Parse("#EF4444");     // Red 500
            var statusInfo = SKColor.Parse("#3B82F6");       // Blue 500

            LiveCharts.Configure(config => config
                .AddSkiaSharp()
                .AddDefaultMappers()
                .AddDarkTheme()  // Start with dark as base, we customize below
                .HasTextSettings(new TextSettings { DefaultTypeface = ChartTypeface() })
            );
        }

        // User-scoped mutex: allows multiple Windows users to each run their own instance
        private static readonly string MutexName = Services.PulseInstance.SingleInstanceMutexName;
        private static Mutex? _mutex;
        private static bool _ownsMutex;

        // `pulse stop` signals this event; Pulse then quits the same way as tray → Exit.
        private EventWaitHandle? _exitRequest;
        private RegisteredWaitHandle? _exitRequestWait;

        // Opening Pulse (Start menu, desktop icon) while it runs in the notification area signals
        // this event; Pulse then shows its window. Ignored for the first minute, when duplicate
        // sign-in launches arrive, so Windows startup never puts a window on the desktop.
        private EventWaitHandle? _showRequest;
        private RegisteredWaitHandle? _showRequestWait;
        private static readonly TimeSpan IgnoreShowRequestsAfterStart = TimeSpan.FromMinutes(1);
        private readonly System.Diagnostics.Stopwatch _sinceStart = System.Diagnostics.Stopwatch.StartNew();

        // Writes live.json every 30 s for the command-line tool.
        private System.Threading.Timer? _liveSnapshotTimer;
        private string? _liveSnapshotPath;

        public CoreLogic.ScreenTimeTracker ScreenTracker { get; private set; } = null!;
        public CoreLogic.AppUsageTracker AppTracker { get; private set; } = null!;
        public Services.AppLimitService AppLimitSvc { get; private set; } = null!;
        public Services.WebsiteUsageService WebsiteUsageSvc { get; private set; } = null!;
        private Services.SoundMonitoringService? _soundService;

        public CoreLogic.SoundExposureManager SoundExposureMgr { get; } = new();

        protected override void OnStartup(System.Windows.StartupEventArgs e)
        {
            Services.StartupService.DetectStartupLaunch(e.Args);

            // Pages read live (unsaved) totals from the running trackers. Evaluated on each call,
            // so it falls back to saved data until the trackers below have started.
            Services.LiveUsageProvider.LiveActiveTime = () => ScreenTracker?.CurrentActiveTime;
            Services.LiveUsageProvider.LiveAppSessionsForRange = (start, end) => AppTracker?.GetSessionsForRange(start, end);
            Services.LiveUsageProvider.LiveSoundSession = () => SoundExposureMgr.CurrentSession;

            // Global exception handlers - catch unhandled crashes
            DispatcherUnhandledException += OnDispatcherUnhandledException;
            AppDomain.CurrentDomain.UnhandledException += OnUnhandledException;
            System.Threading.Tasks.TaskScheduler.UnobservedTaskException += OnUnobservedTaskException;

            // The legacy data folder was already moved in Main (before App was constructed).
            Services.StartupService.EnsureStartupArguments();

            // Initialize logging
            Services.LogService.Initialize();
            Services.LogService.Info("App starting up");
            if (Services.DataMigrationService.FolderMoveResult is { } moveResult)
                Services.LogService.Warning(moveResult);

            // UI language: must be set before any window or page is created.
            Helpers.Loc.Apply(new Services.SettingsService().LoadLanguage());

            // Single instance check
            _mutex = new Mutex(true, MutexName, out bool isNewInstance);
            _ownsMutex = isNewInstance;
            if (!isNewInstance)
            {
                Services.LogService.Info(Services.StartupService.IsStartupLaunch
                    ? "Silent startup activation ignored because Pulse is already running"
                    : "Interactive launch: asking the running Pulse to show its window");

                // Duplicate activations must never put UI on the desktop. Windows can invoke
                // both a legacy Run entry and a packaged StartupTask during sign-in, and older
                // registrations do not always carry the --startup marker. This launch never shows
                // UI itself; an interactive one asks the running Pulse, which ignores the request
                // during the first minute after a sign-in start (when those duplicates arrive).
                if (!Services.StartupService.IsStartupLaunch)
                    Services.PulseInstance.RequestShow();
                Shutdown();
                return;
            }

            base.OnStartup(e);

            // Apply saved theme (swaps palette + MaterialDesign)
            var themeService = new Services.ThemeService();
            var savedMode = themeService.Load();
            themeService.ApplyTheme(savedMode);

            // Configure LiveCharts2 theme to match
            bool isDark = savedMode switch
            {
                ViewModels.AppTheme.Light => false,
                ViewModels.AppTheme.Dark => true,
                _ => themeService.IsSystemInDarkMode()
            };
            ConfigureLiveChartsTheme(isDark);

            // Initialize database & trackers
            Services.DatabaseService.GetConnection();
            // One-time (idempotent) migration: canonicalize app-category keys so Focus Mode
            // categories reconcile with the Dashboard/Report category attribution.
            try { Services.DatabaseService.NormalizeAppCategoryKeys(); }
            catch (Exception ex) { Services.LogService.Warning($"AppCategory normalization skipped: {ex.Message}"); }
            // Idempotent: suggests categories for known apps seen recently that have no
            // AppCategory row yet. Never touches a row that already exists.
            Services.CategoryRuleService.ApplyRulesToUncategorized();
            RunDailyRetentionPurge();
            // The pages are built with the window and read these trackers, so create them first.
            ScreenTracker = new CoreLogic.ScreenTimeTracker();
            AppTracker = new CoreLogic.AppUsageTracker();

            // Construct the shell explicitly instead of using StartupUri. A Windows-startup
            // activation therefore creates the tray icon and background services without ever
            // showing, loading, or briefly flashing a window on the desktop/taskbar.
            var shellWindow = new MainWindow.MainWindow();
            MainWindow = shellWindow;
            if (!Services.StartupService.IsStartupLaunch)
                shellWindow.Show();

            ScreenTracker.Start();
            AppTracker.Start();
            AppLimitSvc = new Services.AppLimitService(AppTracker);
            AppLimitSvc.Start();
            StartCommandLineSupport();

            // Test runs only: needs --test-notify plus PULSE_TEST_MODE=1, so it never happens in normal use.
            var testAlert = Services.TestNotifyRequest.Parse(e.Args,
                Environment.GetEnvironmentVariable(Services.TestNotifyRequest.ModeVariable));
            if (testAlert != null)
                shellWindow.ShowTestNotification(testAlert);
            // StartupUri (handled inside base.OnStartup above) constructs MainWindow before this
            // point, so it's already available to wire the notification callback into.
            if (Current.MainWindow is MainWindow.MainWindow mainWindow)
                AppLimitSvc.LimitReached += mainWindow.OnAppLimitReached;

            WebsiteUsageSvc = new Services.WebsiteUsageService();
            if (new Services.SettingsService().LoadWebsiteTrackingEnabled())
                WebsiteUsageSvc.Start();

            _soundService = new Services.SoundMonitoringService(SoundExposureMgr);

            Services.LogService.Info("Trackers started successfully");

            // Subscribe to system events for pause/resume tracking
            SystemEvents.SessionSwitch += OnSessionSwitch;
            SystemEvents.PowerModeChanged += OnPowerModeChanged;

            // Background updates (also after a sign-in start): checks 60 s after start, then every 24 h,
            // as the user's update mode allows. Not for the Store build, which the Store updates.
            if (!Services.PackagedAppInfo.IsPackaged && Velopack.Locators.VelopackLocator.IsCurrentSet)
            {
                _updateBackground = new Services.UpdateBackground(
                    version => Dispatcher.BeginInvoke(() => shellWindow.ShowUpdateReadyNotification(version)),
                    version => Dispatcher.BeginInvoke(() => shellWindow.ShowUpdateInstalledNotification(version)));
                _updateBackground.Start();
            }
        }

        private Services.UpdateBackground? _updateBackground;

        /// <summary>
        /// Handles unhandled exceptions on the UI dispatcher thread.
        /// Shows a user-friendly error dialog and logs the crash.
        /// </summary>
        /// <summary>
        /// Run the usage-history retention purge at most once per calendar day. Keeps the DB from
        /// growing forever; the retention window is configurable in Settings (0 = keep forever).
        /// </summary>
        private static void RunDailyRetentionPurge()
        {
            try
            {
                var settings = new Services.SettingsService();
                var today = DateOnly.FromDateTime(DateTime.Today).DayNumber;
                if (settings.LoadLastRetentionPurgeDay() == today)
                    return;

                var months = settings.LoadRetentionMonths();
                if (months > 0)
                {
                    var cutoff = DateTime.Today.AddMonths(-months);
                    Services.DatabaseService.PurgeDataOlderThan(cutoff);
                    Services.LogService.Info($"Retention purge: removed usage older than {cutoff:yyyy-MM-dd}");
                }

                settings.SaveLastRetentionPurgeDay(today);
            }
            catch (Exception ex)
            {
                Services.LogService.Warning($"Retention purge skipped: {ex.Message}");
            }
        }

        private void OnDispatcherUnhandledException(object sender, System.Windows.Threading.DispatcherUnhandledExceptionEventArgs e)
        {
            Services.LogService.Error("Unhandled UI exception", e.Exception);

            try
            {
                // Background startup and teardown are intentionally silent. If the main window
                // is visible, retain the useful user-facing error; otherwise the log is enough.
                if (!Services.StartupService.IsStartupLaunch
                    && !Dispatcher.HasShutdownStarted
                    && Current?.MainWindow?.IsVisible == true)
                {
                    System.Windows.MessageBox.Show(
                        Helpers.Loc.Format("App_UnexpectedError", e.Exception.Message),
                        Helpers.Loc.Get("App_ErrorTitle"),
                        System.Windows.MessageBoxButton.OK,
                        System.Windows.MessageBoxImage.Error);
                }
            }
            catch
            {
                // If we can't show a dialog, just log and continue
            }

            e.Handled = true; // Prevent app crash for recoverable exceptions
        }

        /// <summary>
        /// Handles unhandled exceptions on non-UI threads (fatal).
        /// </summary>
        private void OnUnhandledException(object sender, UnhandledExceptionEventArgs e)
        {
            if (e.ExceptionObject is Exception ex)
            {
                Services.LogService.Error("Fatal unhandled exception", ex);
            }
        }

        /// <summary>
        /// Handles unobserved Task exceptions (prevents silent failures).
        /// </summary>
        private void OnUnobservedTaskException(object? sender, System.Threading.Tasks.UnobservedTaskExceptionEventArgs e)
        {
            Services.LogService.Error("Unobserved task exception", e.Exception);
            e.SetObserved(); // Prevent process termination
        }

        /// <summary>
        /// Handles session switch events (lock/unlock, logoff, etc.)
        /// </summary>
        private void OnSessionSwitch(object sender, SessionSwitchEventArgs e)
        {
            switch (e.Reason)
            {
                case SessionSwitchReason.SessionLock:
                case SessionSwitchReason.SessionLogoff:
                case SessionSwitchReason.ConsoleDisconnect:
                case SessionSwitchReason.RemoteDisconnect:
                    // Screen locked or user logged off - pause tracking
                    ScreenTracker?.Pause();
                    AppTracker?.Stop();
                    WebsiteUsageSvc?.Stop();
                    break;

                case SessionSwitchReason.SessionUnlock:
                case SessionSwitchReason.SessionLogon:
                case SessionSwitchReason.ConsoleConnect:
                case SessionSwitchReason.RemoteConnect:
                    // Screen unlocked or user logged on - resume tracking
                    ScreenTracker?.Resume();
                    AppTracker?.Start();
                    ResumeWebsiteTrackingIfEnabled();
                    break;
            }
        }

        /// <summary>
        /// Handles power mode changes (sleep, hibernate, resume)
        /// </summary>
        private void OnPowerModeChanged(object sender, PowerModeChangedEventArgs e)
        {
            switch (e.Mode)
            {
                case PowerModes.Suspend:
                    // PC going to sleep/hibernate - pause tracking
                    ScreenTracker?.Pause();
                    AppTracker?.Stop();
                    WebsiteUsageSvc?.Stop();
                    break;

                case PowerModes.Resume:
                    // PC waking up - resume tracking
                    ScreenTracker?.Resume();
                    AppTracker?.Start();
                    ResumeWebsiteTrackingIfEnabled();
                    break;
            }
        }

        /// <summary>
        /// Website tracking is opt-in, so unlike ScreenTracker/AppTracker it must not
        /// unconditionally restart on lock/sleep resume - only if the user actually turned it on.
        /// </summary>
        private void ResumeWebsiteTrackingIfEnabled()
        {
            if (WebsiteUsageSvc != null && new Services.SettingsService().LoadWebsiteTrackingEnabled())
                WebsiteUsageSvc.Start();
        }

        /// <summary>Live snapshot + exit request used by the `pulse` command-line tool.</summary>
        private void StartCommandLineSupport()
        {
            try
            {
                _liveSnapshotPath = Services.LiveSnapshot.PathIn(
                    System.IO.Path.GetDirectoryName(Services.DatabaseService.GetDatabaseFilePath())!);
                _liveSnapshotTimer = new System.Threading.Timer(_ => WriteLiveSnapshot(), null, TimeSpan.Zero, TimeSpan.FromSeconds(30));
            }
            catch (Exception ex)
            {
                Services.LogService.Warning($"Live snapshot disabled: {ex.Message}");
            }

            try
            {
                _exitRequest = new EventWaitHandle(false, EventResetMode.AutoReset, Services.PulseInstance.ExitRequestEventName);
                _exitRequestWait = ThreadPool.RegisterWaitForSingleObject(_exitRequest, (_, _) =>
                    Dispatcher.BeginInvoke(() =>
                    {
                        Services.LogService.Info("Exit requested from the command line");
                        (MainWindow as MainWindow.MainWindow)?.ExitApplication();
                    }), null, Timeout.Infinite, executeOnlyOnce: true);
            }
            catch (Exception ex)
            {
                Services.LogService.Warning($"Command-line exit request unavailable: {ex.Message}");
            }

            try
            {
                _showRequest = new EventWaitHandle(false, EventResetMode.AutoReset, Services.PulseInstance.ShowRequestEventName);
                _showRequestWait = ThreadPool.RegisterWaitForSingleObject(_showRequest, (_, _) =>
                {
                    // Only a sign-in start can receive the duplicate activations described above.
                    if (Services.StartupService.IsStartupLaunch && _sinceStart.Elapsed < IgnoreShowRequestsAfterStart)
                    {
                        Services.LogService.Info("Show request ignored while Pulse is starting");
                        return;
                    }
                    Dispatcher.BeginInvoke(() => (MainWindow as MainWindow.MainWindow)?.ShowWindow());
                }, null, Timeout.Infinite, executeOnlyOnce: false);
            }
            catch (Exception ex)
            {
                Services.LogService.Warning($"Show request unavailable: {ex.Message}");
            }
        }

        private void WriteLiveSnapshot()
        {
            try
            {
                if (_liveSnapshotPath == null || ScreenTracker == null || AppTracker == null) return;
                var app = AppTracker.CurrentSession;
                Services.LiveSnapshot.Write(_liveSnapshotPath, new Services.LiveSnapshot
                {
                    WrittenAt = DateTime.Now,
                    ActiveSeconds = (int)ScreenTracker.CurrentActiveTime.TotalSeconds,
                    AppName = app?.AppName,
                    ExecutablePath = app?.ExecutablePath,
                    AppStart = app?.StartTime
                });
            }
            catch (Exception ex)
            {
                System.Diagnostics.Debug.WriteLine($"[LiveSnapshot] write failed: {ex.Message}");
            }
        }

        protected override void OnExit(System.Windows.ExitEventArgs e)
        {
            Services.LogService.Info("App shutting down");

            _exitRequestWait?.Unregister(null);
            _exitRequest?.Dispose();
            _showRequestWait?.Unregister(null);
            _showRequest?.Dispose();
            _liveSnapshotTimer?.Dispose();
            _updateBackground?.Dispose();

            // "Install automatically": the updater installs a downloaded update once this process has exited.
            if (!Services.PackagedAppInfo.IsPackaged && !Services.UpdateService.HandedToUpdater
                && new Services.SettingsService().LoadUpdateMode() == Models.UpdateMode.Automatic)
                new Services.UpdateService().ApplyAfterExit(restart: false);

            // Unsubscribe from system events
            SystemEvents.SessionSwitch -= OnSessionSwitch;
            SystemEvents.PowerModeChanged -= OnPowerModeChanged;

            ScreenTracker?.Stop();
            ScreenTracker?.Dispose();
            AppLimitSvc?.Dispose();
            AppTracker?.Stop();
            AppTracker?.Dispose();
            WebsiteUsageSvc?.Dispose();
            SoundExposureMgr?.Dispose();
            _soundService?.Dispose();

            // Close database connection last (after all trackers have saved)
            Services.DatabaseService.CloseConnection();
            if (_liveSnapshotPath != null) Services.LiveSnapshot.Delete(_liveSnapshotPath);

            Services.LogService.Info("App shutdown complete");

            // Clear ownership before releasing so a teardown exception cannot make WPF attempt
            // to release the same mutex again during a re-entrant shutdown.
            var mutex = _mutex;
            var ownedMutex = _ownsMutex;
            _mutex = null;
            _ownsMutex = false;
            if (ownedMutex && mutex != null)
            {
                try { mutex.ReleaseMutex(); }
                catch (ApplicationException ex)
                {
                    Services.LogService.Warning($"Single-instance mutex was not owned during shutdown: {ex.Message}");
                }
            }
            mutex?.Dispose();
            base.OnExit(e);
        }
    }
}
