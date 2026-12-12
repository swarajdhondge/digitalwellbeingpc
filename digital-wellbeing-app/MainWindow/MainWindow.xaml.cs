using System;
using System.ComponentModel;
using System.Drawing;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Forms;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media.Animation;
using digital_wellbeing_app.Helpers;
using digital_wellbeing_app.Views.AppUsage;
using digital_wellbeing_app.Views.Dashboard;
using digital_wellbeing_app.Views.Focus;
using digital_wellbeing_app.Views.Limits;
using digital_wellbeing_app.Views.Reports;
using digital_wellbeing_app.Views.Screen;
using digital_wellbeing_app.Views.Help;
using digital_wellbeing_app.Views.Settings;
using digital_wellbeing_app.Views.Sound;
using digital_wellbeing_app.Views.Welcome;
using MaterialDesignThemes.Wpf;
using Microsoft.Win32;
using Microsoft.Toolkit.Uwp.Notifications;

namespace digital_wellbeing_app.MainWindow
{
    public partial class MainWindow : Window
    {
        private NotifyIcon? _trayIcon;
        private readonly DashboardView _dashboardView = new();
        private readonly ScreenView _screenView = new();
        private readonly SoundTimelineView _soundView = new();
        private readonly AppUsageView _appUsageView = new();
        private readonly FocusView _focusView = new();
        private readonly AppLimitsView _limitsView = new();
        private readonly WeeklyReportView _reportsView = new();
        private readonly HelpView _helpView = new();
        private readonly SettingsView _settingsView = new();

        // Break reminder service
        private Services.BreakReminderService? _breakReminderService;

        // Focus session service
        private Services.FocusSessionService? _focusSessionService;
        private string _currentDistractingApp = string.Empty;

        // Wind Down service
        private Services.WindDownService? _windDownService;

        // OS-level Windows Focus session integration
        private Platform.Windows.WindowsFocusIntegration? _windowsFocusIntegration;

        // Goal notification tracking
        private System.Windows.Threading.DispatcherTimer? _goalCheckTimer;

        // True once the user has chosen a real exit (tray "Exit", Windows logoff/shutdown).
        // Distinguishes a genuine quit from clicking the window's X, which — when close-to-tray
        // is enabled — hides to the tray and keeps tracking instead of terminating.
        private bool _isExiting;

        public MainWindow()
        {
            InitializeComponent();

            // Screenshot mode (flag file dropped by the capture pipeline under %LocalAppData%\Pulse):
            // make the window edge-to-edge opaque so captures have no desktop bleed and need no
            // cropping. The transparent frame is the Window's own Background="Transparent" (needed
            // for the drop shadow) plus WindowBorder's 10px margin + rounded corners; an opaque
            // window background fills all of it. A file flag under the known DB folder is used
            // because env vars don't reliably reach the FlaUI-launched process.
            try
            {
                var flag = System.IO.Path.Combine(
                    Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                    "Pulse", ".screenshot-mode");
                if (Environment.GetEnvironmentVariable("PULSE_SCREENSHOT_MODE") == "1"
                    || System.IO.File.Exists(flag))
                {
                    Background = System.Windows.Media.Brushes.Black;
                    WindowBorder.Margin = new Thickness(0);
                    WindowBorder.CornerRadius = new CornerRadius(0);
                    WindowShadow.Visibility = Visibility.Collapsed;
                }
            }
            catch { /* never let screenshot mode break startup */ }

            // Set version dynamically from assembly PE file version info
            try
            {
                var location = System.Reflection.Assembly.GetExecutingAssembly().Location;
                if (!string.IsNullOrEmpty(location))
                {
                    var fvi = System.Diagnostics.FileVersionInfo.GetVersionInfo(location);
                    SidebarVersionText.Text = $"v{fvi.ProductVersion ?? "2.6.0"}";
                }
            }
            catch { /* Keep default text from XAML */ }

            InitTrayIcon();
            RegisterToastActivation();
            InitBreakReminder();
            InitFocusSession();
            InitWindDown();
            InitWindowsFocusIntegration();
            InitHearingAlert();
            InitGoalNotification();

            // Show welcome screen on first run, otherwise show dashboard
            var firstRunSettings = new Services.SettingsService();
            if (!firstRunSettings.LoadFirstRunCompleted())
            {
                var welcomeView = new WelcomeView();
                welcomeView.Completed += () => Dashboard_Click(null, new RoutedEventArgs());
                MainContent.Content = welcomeView;
            }
            else
            {
                MainContent.Content = _dashboardView;
            }

            // Initialise Pulse shell state: active rail item, section accent, theme icon, greeting
            NavDashboard.IsChecked = true;
            Services.ThemeService.SetSection("Dashboard");
            TitleText.Text = Greeting();
            SubtitleText.Text = TodaySubtitle();
            RefreshThemeToggleIcon();

            // Restore saved window position/size
            FitToWorkArea();
            RestoreWindowState();

            // Handle maximize state for proper corner radius
            StateChanged += MainWindow_StateChanged;

            // Subscribe to system events for pause/resume of services
            SystemEvents.SessionSwitch += OnSystemSessionSwitch;
            SystemEvents.PowerModeChanged += OnSystemPowerModeChanged;
            SystemEvents.TimeChanged += OnSystemTimeChanged;

            // A Windows logoff/shutdown is a real exit — never let close-to-tray cancel it.
            if (System.Windows.Application.Current != null)
                System.Windows.Application.Current.SessionEnding += (_, _) => _isExiting = true;
        }

        private void InitFocusSession()
        {
            _focusSessionService = new Services.FocusSessionService();
            _focusSessionService.DistractingAppDetected += OnDistractingAppDetected;
            _focusSessionService.SessionEnded += OnFocusSessionEnded;
        }

        /// <summary>
        /// Get the focus session service for child views
        /// </summary>
        public Services.FocusSessionService? GetFocusSessionService()
        {
            return _focusSessionService;
        }

        /// <summary>
        /// Wired from App.xaml.cs to AppLimitService.LimitReached once both the service and this
        /// window exist (the service is constructed after MainWindow, since StartupUri creates the
        /// window before App.OnStartup gets to its tracker/service setup).
        /// </summary>
        public void OnAppLimitReached(string appName, string executablePath, Models.FocusEnforcementLevel level)
        {
            Dispatcher.Invoke(() => ShowAppLimitNotification(appName, level));
        }

        /// <summary>
        /// Wires the OS-level Windows Focus session (Settings > Focus) to auto-start a Pulse focus
        /// session. Always subscribed - the opt-out setting is checked per-event in the handler
        /// (not by conditionally subscribing) so toggling it in Settings takes effect immediately
        /// without needing to tear down and rebuild the subscription.
        /// </summary>
        private void InitWindowsFocusIntegration()
        {
            _windowsFocusIntegration = new Platform.Windows.WindowsFocusIntegration();
            Services.LogService.Info(
                $"WindowsFocusIntegration: IsSupported={_windowsFocusIntegration.IsSupported}, " +
                $"Packaged={Services.PackagedAppInfo.IsPackaged}");
            _windowsFocusIntegration.FocusActiveChanged += OnWindowsFocusActiveChanged;
            _windowsFocusIntegration.Start();
        }

        private void OnWindowsFocusActiveChanged(bool isFocusActive)
        {
            Dispatcher.Invoke(() =>
            {
                if (!new Services.SettingsService().LoadWindowsFocusIntegrationEnabled()) return;
                _focusSessionService?.OnWindowsFocusActiveChanged(isFocusActive);
            });
        }

        /// <summary>
        /// Wires the hearing-threshold alert to the shared notification helper. SoundExposureMgr is a property initializer on App (runs during App's own
        /// construction, before OnStartup), so - unlike AppLimitSvc/WebsiteUsageSvc - it's already
        /// available here in MainWindow's constructor, no ordering workaround needed.
        /// </summary>
        private void InitHearingAlert()
        {
            var mgr = (System.Windows.Application.Current as App)?.SoundExposureMgr;
            if (mgr != null)
                mgr.OnThresholdExceeded += OnHearingThresholdExceeded;
        }

        private void OnHearingThresholdExceeded(object? sender, EventArgs e)
        {
            if (!new Services.SettingsService().LoadHearingAlertsEnabled()) return;
            Dispatcher.Invoke(ShowHearingAlert);
        }

        private void ShowHearingAlert() =>
            ShowNotification(Loc.Get("Notify_HearingAlertTitle"), Loc.Get("Notify_HearingAlertBody"), Services.NotificationRouting.Hearing);

        private void OnDistractingAppDetected(string appName, string executablePath)
        {
            // Store the app name for when user responds to the warning
            _currentDistractingApp = appName;

            // Show notification (balloon + in-app overlay)
            Dispatcher.Invoke(() =>
            {
                ShowFocusWarningNotification(appName);
            });
        }

        private void ShowFocusWarningNotification(string appName)
        {
            if (_focusSessionService == null) return;

            var remaining = _focusSessionService.TimeRemaining;
            var timeText = $"{(int)remaining.TotalMinutes}:{remaining.Seconds:D2}";

            // Update the in-app overlay
            DistractingAppName.Text = appName;
            FocusTimeRemaining.Text = Loc.Format("Shell_FocusTimeRemaining", timeText);

            // Clicking the notification brings Pulse forward and shows the overlay
            ShowFocusWarning(appName, timeText);
        }

        private void ShowFocusWarning(string appName, string timeText)
        {
            _currentDistractingApp = appName;   // so the click opens the overlay
            ShowNotification(Loc.Get("Notify_DistractingAppTitle"), Loc.Format("Notify_DistractingAppBody", appName, timeText),
                Services.NotificationRouting.Focus);
        }

        private void OnFocusSessionEnded(bool completed)
        {
            Dispatcher.Invoke(() =>
            {
                FocusWarningOverlay.Visibility = Visibility.Collapsed;
            });
        }

        #region Wind Down Mode

        private void InitWindDown()
        {
            _windDownService = new Services.WindDownService();
            _windDownService.LoadSettings();
            _windDownService.WindDownStarted += OnWindDownStarted;
            _windDownService.WindDownEnded += OnWindDownEnded;
            _windDownService.Start();

            // Check if we're already in Wind Down mode when the app starts
            if (_windDownService.IsWindDownActive && _windDownService.ShowVisualCue)
            {
                UpdateWindDownVisual(true);
            }
        }

        private void OnWindDownStarted()
        {
            Dispatcher.Invoke(() =>
            {
                System.Diagnostics.Debug.WriteLine("[WindDown] Wind Down mode started");

                // Show notification if enabled and not shown yet this session
                if (_windDownService?.ShowNotification == true && !_windDownService.HasNotificationBeenShown)
                {
                    ShowWindDownNotification();
                    _windDownService.MarkNotificationShown();
                }

                // Show visual cue if enabled
                if (_windDownService?.ShowVisualCue == true)
                {
                    UpdateWindDownVisual(true);
                }
            });
        }

        private void OnWindDownEnded()
        {
            Dispatcher.Invoke(() =>
            {
                System.Diagnostics.Debug.WriteLine("[WindDown] Wind Down mode ended");
                UpdateWindDownVisual(false);
            });
        }

        private void ShowWindDownNotification()
        {
            // Include daily summary in the notification
            string summary = "";
            try
            {
                var app = System.Windows.Application.Current as App;
                if (app?.ScreenTracker != null)
                {
                    var activeTime = app.ScreenTracker.CurrentActiveTime;
                    summary = "\n" + Loc.Format("WindDown_SummaryToday", (int)activeTime.TotalHours, activeTime.Minutes);
                }
            }
            catch { /* ignore - show notification without summary */ }

            ShowNotification(Loc.Get("WindDown_NotifyTitle"), Loc.Format("WindDown_NotifyBody", summary), Services.NotificationRouting.WindDown);
        }

        private void UpdateWindDownVisual(bool active)
        {
            if (active && _windDownService?.ShowVisualCue == true)
            {
                // Set border color based on visual style
                var color = _windDownService.VisualStyle switch
                {
                    Models.WindDownVisualStyle.Amber => System.Windows.Media.Color.FromRgb(245, 158, 11),  // #F59E0B
                    Models.WindDownVisualStyle.Purple => System.Windows.Media.Color.FromRgb(139, 92, 246), // #8B5CF6
                    Models.WindDownVisualStyle.Dim => System.Windows.Media.Color.FromRgb(107, 114, 128),   // #6B7280
                    _ => System.Windows.Media.Color.FromRgb(245, 158, 11)
                };

                WindDownBorder.Visibility = Visibility.Visible;
                WindDownBorder.BorderBrush = new System.Windows.Media.SolidColorBrush(color);
                WindDownBorder.Opacity = _windDownService.VisualOpacity;
            }
            else
            {
                WindDownBorder.Visibility = Visibility.Collapsed;
            }
        }

        /// <summary>
        /// Update Wind Down service with new settings (called from SettingsView)
        /// </summary>
        public void UpdateWindDownService()
        {
            if (_windDownService != null)
            {
                _windDownService.Stop();
                _windDownService.LoadSettings();
                // Pass false to preserve notification state - don't show notification again on settings change
                _windDownService.Start(resetNotification: false);

                // Update visual immediately if settings changed
                if (_windDownService.IsWindDownActive && _windDownService.ShowVisualCue)
                {
                    UpdateWindDownVisual(true);
                }
                else
                {
                    UpdateWindDownVisual(false);
                }
            }
        }

        #endregion

        #region Goal Notifications

        private void InitGoalNotification()
        {
            // Check screen time goal every 60 seconds
            _goalCheckTimer = new System.Windows.Threading.DispatcherTimer
            {
                Interval = TimeSpan.FromSeconds(60)
            };
            _goalCheckTimer.Tick += OnGoalCheckTick;
            _goalCheckTimer.Start();
        }

        private void OnGoalCheckTick(object? sender, EventArgs e)
        {
            try
            {
                var app = System.Windows.Application.Current as App;
                if (app?.ScreenTracker == null) return;

                var goalService = new Services.GoalService();
                var goal = goalService.GetDailyScreenTimeGoal();
                if (goal == null) return;

                var currentTime = app.ScreenTracker.CurrentActiveTime;
                if (!goalService.IsOverGoal(currentTime)) return;

                var now = DateTime.Now;
                if (!Services.GoalService.IsReminderDue(goalService.GoalNotificationsEnabled,
                        goalService.RemindEveryMinutes, goalService.LastReminder, now))
                    return;

                goalService.MarkReminded(now);
                ShowGoalReachedNotification(goal.Value, currentTime);
            }
            catch (Exception ex)
            {
                Services.LogService.Warning($"Goal check error: {ex.Message}");
            }
        }

        private void ShowGoalReachedNotification(int goalMinutes, TimeSpan currentTime)
        {
            var goalFormatted = goalMinutes >= 60
                ? Loc.Format("Goal_HoursMinutes", goalMinutes / 60, goalMinutes % 60)
                : Loc.Format("Goal_Minutes", goalMinutes);
            var currentFormatted = Loc.Format("Goal_HoursMinutes", (int)currentTime.TotalHours, currentTime.Minutes);

            ShowNotification(Loc.Get("Goal_ReachedTitle"), Loc.Format("Goal_ReachedBody", currentFormatted, goalFormatted),
                Services.NotificationRouting.Goal);
        }

        #endregion

        private void BackToWorkButton_Click(object sender, RoutedEventArgs e)
        {
            // Dismiss warning - if user goes back to the same app, warn immediately
            _focusSessionService?.DismissWarning(_currentDistractingApp);
            _currentDistractingApp = string.Empty;
            FocusWarningOverlay.Visibility = Visibility.Collapsed;
            // The distracting app was already minimized by the service (in Block mode)
            // or user is just acknowledging (in Warn mode)
        }

        private void ContinueAnywayButton_Click(object sender, RoutedEventArgs e)
        {
            // Record the override and allow this app for the rest of the session
            _focusSessionService?.RecordDistractionOverride();
            _focusSessionService?.AllowAppForSession(_currentDistractingApp);
            _currentDistractingApp = string.Empty;
            FocusWarningOverlay.Visibility = Visibility.Collapsed;
        }

        private void FocusBackdrop_Click(object sender, MouseButtonEventArgs e)
        {
            // Clicking backdrop = back to work (don't allow the app)
            _focusSessionService?.DismissWarning(_currentDistractingApp);
            _currentDistractingApp = string.Empty;
            FocusWarningOverlay.Visibility = Visibility.Collapsed;
        }

        #region End Session Confirmation

        /// <summary>
        /// Show the custom end session confirmation dialog
        /// </summary>
        public void ShowEndSessionConfirmation()
        {
            if (_focusSessionService == null || !_focusSessionService.IsInFocusMode)
            {
                return;
            }

            var remaining = _focusSessionService.TimeRemaining;
            var timeText = $"{(int)remaining.TotalMinutes}:{remaining.Seconds:D2}";
            EndSessionMessage.Text = Loc.Format("Shell_EndSessionMessage", timeText);
            EndSessionOverlay.Visibility = Visibility.Visible;
        }

        private void KeepGoingButton_Click(object sender, RoutedEventArgs e)
        {
            EndSessionOverlay.Visibility = Visibility.Collapsed;
        }

        private void ConfirmEndSessionButton_Click(object sender, RoutedEventArgs e)
        {
            EndSessionOverlay.Visibility = Visibility.Collapsed;
            _focusSessionService?.EndSession(false);
        }

        private void EndSessionBackdrop_Click(object sender, MouseButtonEventArgs e)
        {
            // Clicking backdrop = keep going
            EndSessionOverlay.Visibility = Visibility.Collapsed;
        }

        #endregion

        private void InitBreakReminder()
        {
            _breakReminderService = new Services.BreakReminderService();
            _breakReminderService.LoadSettings();
            _breakReminderService.BreakDue += OnBreakDue;
            _breakReminderService.BreakDismissed += OnBreakDismissed;
            _breakReminderService.Start();
        }

        // Track if a break notification is still waiting (a click on it only counts while this is set)
        private bool _breakNotificationPending = false;

        private void OnBreakDue()
        {
            // Show break notification on UI thread
            Dispatcher.Invoke(() =>
            {
                bool windowShown = IsVisible && WindowState != WindowState.Minimized;
                // An open Pulse window isn't one the user is looking at: with another app in
                // front, the in-window overlay alone goes unseen and the break sits pending until
                // Pulse is opened again (issue #60). Only skip the notification when Pulse is
                // the window in front. Asked from Windows: WPF's IsActive was seen to stay true after
                // another app had been brought to the front.
                bool pulseInFront = windowShown
                    && Platform.Windows.NativeMethods.GetForegroundWindow() == new WindowInteropHelper(this).Handle;
                Services.LogService.Info($"Break due (window shown: {windowShown}, Pulse in front: {pulseInFront})");

                // Overlay waits in the window, so it's there whenever the user switches back.
                if (windowShown)
                    ShowBreakOverlay();

                if (pulseInFront)
                {
                    // Play system sound if enabled (only for overlay, notifications have their own)
                    if (_breakReminderService?.SoundEnabled == true)
                    {
                        System.Media.SystemSounds.Asterisk.Play();
                    }
                }
                else
                {
                    ShowBreakNotification();
                }
            });
        }

        private void ShowBreakNotification()
        {
            _breakNotificationPending = true;   // so the click opens the overlay
            ShowNotification(Loc.Get("Shell_TimeBreak"), Loc.Get("Break_FollowRule"), Services.NotificationRouting.Break);
        }

        /// <summary>
        /// Windows only shows a toast sent under this process's own app identity: the Store
        /// package's, or the one Velopack gives the Setup.exe install (its Start menu shortcut
        /// carries the same ID). A toast under any other ID is stored but never shown, so without
        /// an identity this is false and the alert goes to the tray balloon.
        /// </summary>
        private static bool HasToastIdentity()
            => Services.PackagedAppInfo.IsPackaged
               || (GetCurrentProcessExplicitAppUserModelID(out var appId) == 0 && !string.IsNullOrEmpty(appId));

        [System.Runtime.InteropServices.DllImport("shell32.dll")]
        private static extern int GetCurrentProcessExplicitAppUserModelID(
            [System.Runtime.InteropServices.MarshalAs(System.Runtime.InteropServices.UnmanagedType.LPWStr)] out string appId);

        /// <summary>
        /// A toast that has left the screen sits in the Notification Center, and a click there is
        /// not delivered to the toast object. Windows hands it to a COM activator registered for
        /// the app instead (and starts Pulse first if it is not running). The toolkit registers
        /// that activator when this handler is added, so it is added once, at startup.
        /// </summary>
        private void RegisterToastActivation()
        {
            try
            {
                if (HasToastIdentity())
                    ToastNotificationManagerCompat.OnActivated += OnToastActivated;
            }
            catch (Exception ex)
            {
                Services.LogService.Warning($"Toast activation not registered: {ex.Message}");
            }
        }

        // Runs on a COM thread: hand over to the UI thread.
        private void OnToastActivated(ToastNotificationActivatedEventArgsCompat e)
        {
            var args = ToastArguments.Parse(e.Argument);
            args.TryGetValue(Services.NotificationRouting.ArgumentName, out string? action);
            Dispatcher.BeginInvoke(() => HandleNotificationClick(action));
        }

        /// <summary>Brings Pulse forward, then does what the clicked alert is for.</summary>
        private void HandleNotificationClick(string? action)
        {
            Show();
            WindowState = WindowState.Normal;
            Activate();
            Topmost = true;
            Topmost = false;

            switch (Services.NotificationRouting.Resolve(action, _breakNotificationPending, !string.IsNullOrEmpty(_currentDistractingApp)))
            {
                case Services.NotificationTarget.Dashboard: NavigateToDashboard(); break;
                case Services.NotificationTarget.Limits: NavigateToLimits(); break;
                case Services.NotificationTarget.Settings: NavigateToSettings(); break;
                case Services.NotificationTarget.Sound: NavigateToSound(); break;
                case Services.NotificationTarget.BreakOverlay:
                    _breakNotificationPending = false;
                    ShowBreakOverlay();
                    break;
                case Services.NotificationTarget.FocusOverlay:
                    FocusWarningOverlay.Visibility = Visibility.Visible;
                    break;
            }
        }

        /// <summary>
        /// The one way Pulse tells the user something: a Windows toast, or a tray balloon when
        /// there is no app identity. Clicking it brings Pulse forward and opens the place that
        /// <paramref name="action"/> names. Text is escaped by the toolkit, so callers pass plain text.
        /// </summary>
        private void ShowNotification(string title, string body, string action)
        {
            try
            {
                if (!HasToastIdentity())
                    throw new InvalidOperationException("No app identity for notifications");

                new ToastContentBuilder()
                    .AddArgument(Services.NotificationRouting.ArgumentName, action)
                    .AddText(title)
                    .AddText(body)
                    .AddAudio(new Uri("ms-winsoundevent:Notification.Default"))
                    .Show();
            }
            catch (Exception ex)
            {
                Services.LogService.Info($"Toast not available, using tray balloon: {ex.Message}");

                if (_trayIcon != null)
                {
                    _balloonClickAction = () => HandleNotificationClick(action);
                    _trayIcon.BalloonTipTitle = title;
                    _trayIcon.BalloonTipText = body;
                    _trayIcon.BalloonTipIcon = ToolTipIcon.Info;
                    _trayIcon.ShowBalloonTip(8000);
                }
            }
        }

        // What a click on the tray balloon does (a balloon has one shared click event)
        private Action? _balloonClickAction;

        private void TrayIcon_BalloonTipClicked(object? sender, EventArgs e)
        {
            var action = _balloonClickAction;
            _balloonClickAction = null;
            action?.Invoke();
        }

        /// <summary>
        /// Test runs only (see <see cref="Services.TestNotifyRequest"/>): shows one alert at once,
        /// through the same method as the real alert (each alert has one method that both call).
        /// </summary>
        public void ShowTestNotification(string action)
        {
            switch (action)
            {
                case Services.NotificationRouting.Goal:
                    ShowGoalReachedNotification(60, TimeSpan.FromMinutes(61));
                    break;
                case Services.NotificationRouting.Limit:
                    ShowAppLimitNotification("Test app", Models.FocusEnforcementLevel.Warn);
                    break;
                case Services.NotificationRouting.Break:
                    ShowBreakNotification();
                    break;
                case Services.NotificationRouting.WindDown:
                    ShowWindDownNotification();
                    break;
                case Services.NotificationRouting.Focus:
                    ShowFocusWarning("Test app", "10:00");
                    break;
                case Services.NotificationRouting.Hearing:
                    ShowHearingAlert();
                    break;
                case Services.NotificationRouting.Hint:
                    ShowCloseToTrayHint();
                    break;
                case Services.NotificationRouting.Update:
                    ShowUpdateReadyNotification("9.9.9");
                    break;
            }
        }

        /// <summary>An update is downloaded; the click opens Settings, which has "Restart now".</summary>
        public void ShowUpdateReadyNotification(string version) =>
            ShowNotification(Loc.Get("Notify_UpdateReadyTitle"), Loc.Format("Notify_UpdateReadyBody", version), Services.NotificationRouting.Update);

        /// <summary>Says what "Install automatically" installed, once the new version has started.</summary>
        public void ShowUpdateInstalledNotification(string version) =>
            ShowNotification(Loc.Get("Notify_UpdateInstalledTitle"), Loc.Format("Notify_UpdateInstalledBody", version), Services.NotificationRouting.Update);

        /// <summary>Installs the downloaded update: quits like tray > Exit, then the updater starts Pulse again.</summary>
        public void RestartToUpdate()
        {
            if (new Services.UpdateService().ApplyAfterExit(restart: true))
                ExitApplication();
        }

        private void ShowCloseToTrayHint() =>
            ShowNotification(Loc.Get("Tray_StillRunningTitle"), Loc.Get("Tray_StillRunningBody"), Services.NotificationRouting.Hint);

        private void ShowAppLimitNotification(string appName, Models.FocusEnforcementLevel level)
        {
            var body = level == Models.FocusEnforcementLevel.Warn
                ? Loc.Format("Notify_AppLimitWarn", appName)
                : Loc.Format("Notify_AppLimitMinimized", appName);
            ShowNotification(Loc.Get("Notify_AppLimitTitle"), body, Services.NotificationRouting.Limit);
        }

        private void OnBreakDismissed()
        {
            // Hide notification on UI thread
            Dispatcher.Invoke(() =>
            {
                BreakOverlay.Visibility = Visibility.Collapsed;
                _breakNotificationPending = false;
            });
        }

        private void OverlaySnoozeButton_Click(object sender, RoutedEventArgs e)
        {
            if (_breakReminderService != null)
            {
                bool snoozed = _breakReminderService.Snooze(5); // Snooze for 5 minutes
                if (!snoozed)
                {
                    // Max snoozes reached - service auto-dismissed
                    // Overlay will be hidden by OnBreakDismissed
                }
                else
                {
                    BreakOverlay.Visibility = Visibility.Collapsed;
                }
            }
        }

        private void OverlayDismissButton_Click(object sender, RoutedEventArgs e)
        {
            _breakReminderService?.Dismiss();
        }

        private void BreakBackdrop_Click(object sender, MouseButtonEventArgs e)
        {
            // Clicking backdrop dismisses the overlay
            _breakReminderService?.Dismiss();
        }

        private void TurnOffLink_Click(object sender, MouseButtonEventArgs e)
        {
            // Permanently turn off break reminders
            if (_breakReminderService != null)
            {
                _breakReminderService.IsEnabled = false;
                _breakReminderService.Stop();
                _breakReminderService.SaveSettings();
                _breakReminderService.Dismiss();
            }
        }

        /// <summary>
        /// Show the break overlay and update snooze button state
        /// </summary>
        private void ShowBreakOverlay()
        {
            BreakOverlay.Visibility = Visibility.Visible;
            
            // Update snooze button based on remaining snoozes
            if (_breakReminderService != null)
            {
                int remaining = _breakReminderService.MaxSnoozeCount - _breakReminderService.SnoozeCount;
                if (remaining > 0)
                {
                    OverlaySnoozeButton.Content = Loc.Format("Break_SnoozeLeft", remaining);
                    OverlaySnoozeButton.IsEnabled = true;
                }
                else
                {
                    OverlaySnoozeButton.Content = Loc.Get("Break_NoSnoozesLeft");
                    OverlaySnoozeButton.IsEnabled = false;
                }
            }
        }

        /// <summary>
        /// Update break reminder service with new settings (called from SettingsView)
        /// </summary>
        public void UpdateBreakReminderService()
        {
            if (_breakReminderService != null)
            {
                _breakReminderService.Stop();
                _breakReminderService.LoadSettings();
                // Pass false to preserve timer state - don't reset on settings change
                _breakReminderService.Start(resetState: false);
            }
        }

        #region Tray Icon

        private void InitTrayIcon()
        {
            string iconPath = System.IO.Path.Combine(
                AppContext.BaseDirectory,
                "Resources", "Icons", "digital-balance-icon.ico"
            );

            if (!System.IO.File.Exists(iconPath))
            {
                System.Windows.MessageBox.Show(
                    Loc.Format("Shell_TrayIconNotFound", iconPath),
                    Loc.Get("Shell_ErrorCaption"),
                    MessageBoxButton.OK,
                    MessageBoxImage.Error
                );
                return;
            }

            _trayIcon = new NotifyIcon
            {
                Icon = new Icon(iconPath),
                Visible = true,
                Text = "Pulse"
            };

            _trayIcon.ContextMenuStrip = new ContextMenuStrip();

            // Quick navigate
            _trayIcon.ContextMenuStrip.Items.Add(Loc.Get("Tray_OpenDashboard"), null, (s, e) => { ShowWindow(); Dashboard_Click(null, new RoutedEventArgs()); });
            _trayIcon.ContextMenuStrip.Items.Add(Loc.Get("Common_Focus"), null, (s, e) => { ShowWindow(); Focus_Click(null, new RoutedEventArgs()); });
            _trayIcon.ContextMenuStrip.Items.Add(Loc.Get("Tray_Reports"), null, (s, e) => { ShowWindow(); Reports_Click(null, new RoutedEventArgs()); });
            _trayIcon.ContextMenuStrip.Items.Add(new ToolStripSeparator());

            // Focus session toggle
            var focusItem = new ToolStripMenuItem(Loc.Get("Tray_StartFocusSession"));
            focusItem.Click += (s, e) =>
            {
                Dispatcher.Invoke(() =>
                {
                    if (_focusSessionService?.IsInFocusMode == true)
                    {
                        _focusSessionService.EndSession(false);
                    }
                    else
                    {
                        ShowWindow();
                        Focus_Click(null, new RoutedEventArgs());
                    }
                });
            };
            _trayIcon.ContextMenuStrip.Items.Add(focusItem);
            _trayIcon.ContextMenuStrip.Items.Add(new ToolStripSeparator());

            // Settings and Updates
            _trayIcon.ContextMenuStrip.Items.Add(Loc.Get("Common_Settings"), null, (s, e) => { ShowWindow(); Settings_Click(null, new RoutedEventArgs()); });
            _trayIcon.ContextMenuStrip.Items.Add(Loc.Get("Tray_CheckForUpdates"), null, async (s, e) =>
            {
                try
                {
                    // Store build: updates come from the Store, so deep-link to the listing.
                    if (Services.PackagedAppInfo.IsPackaged)
                    {
                        System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo(
                            Services.PackagedAppInfo.GetStoreDeepLink()) { UseShellExecute = true });
                        return;
                    }

                    var updateService = new Services.UpdateService();
                    await Dispatcher.InvokeAsync(async () =>
                    {
                        await updateService.CheckAndPromptUpdateAsync();
                    });
                }
                catch (Exception ex)
                {
                    Services.LogService.Warning($"Manual tray update check failed: {ex.Message}");
                }
            });
            _trayIcon.ContextMenuStrip.Items.Add(new ToolStripSeparator());
            _trayIcon.ContextMenuStrip.Items.Add(Loc.Get("Shell_Exit"), null, (s, e) => ExitApplication());

            // Update focus item text dynamically when menu opens
            _trayIcon.ContextMenuStrip.Opening += (s, e) =>
            {
                focusItem.Text = _focusSessionService?.IsInFocusMode == true
                    ? Loc.Get("Tray_EndFocusSession")
                    : Loc.Get("Tray_StartFocusSession");
            };
            _trayIcon.DoubleClick += (s, e) => ShowWindow();
            
            // A click on a fallback balloon runs that notification's action
            _trayIcon.BalloonTipClicked += TrayIcon_BalloonTipClicked;
        }

        internal void ShowWindow()
        {
            ShowInTaskbar = true;
            Show();
            WindowState = WindowState.Normal;
            Activate();
            
            // If there's a pending break notification, show the overlay
            if (_breakReminderService?.IsBreakPending == true)
            {
                ShowBreakOverlay();
            }
        }

        #endregion

        #region Window Chrome - Title Bar

        private void TitleBar_MouseLeftButtonDown(object sender, MouseButtonEventArgs e)
        {
            if (e.ClickCount == 2)
            {
                // Double-click to maximize/restore
                ToggleMaximize();
            }
            else
            {
                // Drag to move
                if (WindowState == WindowState.Maximized)
                {
                    // Restore before dragging from maximized
                    var point = PointToScreen(e.GetPosition(this));
                    WindowState = WindowState.Normal;
                    Left = point.X - (ActualWidth / 2);
                    Top = point.Y - 20;
                }
                DragMove();
            }
        }

        private void TitleBar_MouseLeftButtonUp(object sender, MouseButtonEventArgs e)
        {
            // Handle window snapping (already handled by DragMove)
        }

        private void ResizeGrip_MouseLeftButtonDown(object sender, MouseButtonEventArgs e)
        {
            if (WindowState == WindowState.Normal)
            {
                // Use native resize from bottom-right corner (WM_SYSCOMMAND + SC_SIZE + WMSZ_BOTTOMRIGHT)
                Platform.Windows.NativeMethods.SendMessage(
                    new WindowInteropHelper(this).Handle, 
                    0x112,      // WM_SYSCOMMAND
                    (IntPtr)0xF008,  // SC_SIZE + WMSZ_BOTTOMRIGHT
                    IntPtr.Zero);
            }
        }

        #endregion

        #region Window Controls

        private void MinimizeButton_Click(object sender, RoutedEventArgs e)
        {
            WindowState = WindowState.Minimized;
        }

        private void MaximizeButton_Click(object sender, RoutedEventArgs e)
        {
            ToggleMaximize();
        }

        private void ToggleMaximize()
        {
            if (WindowState == WindowState.Maximized)
            {
                WindowState = WindowState.Normal;
            }
            else
            {
                WindowState = WindowState.Maximized;
            }
        }

        private void CloseButton_Click(object sender, RoutedEventArgs e)
        {
            Close();
        }

        private void MainWindow_StateChanged(object? sender, EventArgs e)
        {
            if (WindowState == WindowState.Maximized)
            {
                // Remove corner radius and margin when maximized
                WindowBorder.CornerRadius = new CornerRadius(0);
                WindowBorder.Margin = new Thickness(0);
                MaximizeIcon.Kind = PackIconKind.WindowRestore;
            }
            else if (WindowState == WindowState.Normal)
            {
                // Restore corner radius and margin
                WindowBorder.CornerRadius = new CornerRadius(8);
                WindowBorder.Margin = new Thickness(10);
                MaximizeIcon.Kind = PackIconKind.WindowMaximize;
                
                // If restored from minimized and there's a pending break, show overlay
                if (_breakReminderService?.IsBreakPending == true)
                {
                    ShowBreakOverlay();
                }
            }
            else
            {
                // Minimized - just update icon
                MaximizeIcon.Kind = PackIconKind.WindowMaximize;
            }
        }

        #endregion

        #region Window State & Closing

        private void Window_StateChanged(object? sender, EventArgs e)
        {
            if (WindowState == WindowState.Minimized)
                Hide();
        }

        private void Window_Closing(object? sender, CancelEventArgs e)
        {
            // Close-to-tray: unless this is a real exit (tray "Exit" / Windows shutdown), clicking
            // the window's X hides Pulse to the tray and keeps tracking in the background — like
            // Discord/Teams. Quit from the tray icon's Exit item.
            if (!_isExiting && new Services.SettingsService().LoadCloseToTray())
            {
                e.Cancel = true;
                SaveWindowState();
                Hide();
                ShowCloseToTrayHintOnce();
                return;
            }

            // Real exit — persist state and tear everything down.
            SaveWindowState();

            // Unsubscribe from system events
            SystemEvents.SessionSwitch -= OnSystemSessionSwitch;
            SystemEvents.PowerModeChanged -= OnSystemPowerModeChanged;
            SystemEvents.TimeChanged -= OnSystemTimeChanged;

            _goalCheckTimer?.Stop();
            _breakReminderService?.Dispose();
            _focusSessionService?.Dispose();
            _windDownService?.Dispose();
            _windowsFocusIntegration?.Dispose();
            _trayIcon?.Dispose();
        }

        /// <summary>
        /// Fully quit Pulse (bypasses close-to-tray). Used by the tray "Exit" item, the
        /// in-app Exit action and `pulse stop`.
        /// </summary>
        internal void ExitApplication()
        {
            _isExiting = true;
            Close();
        }

        /// <summary>
        /// On the very first close-to-tray, show a one-time notification so the user isn't left
        /// wondering why the window vanished but the app didn't quit. Shown once, then never again.
        /// </summary>
        private void ShowCloseToTrayHintOnce()
        {
            try
            {
                var settings = new Services.SettingsService();
                if (settings.LoadCloseToTrayHintShown()) return;

                ShowCloseToTrayHint();

                settings.SaveCloseToTrayHintShown(true);
            }
            catch { /* a missing hint must never block hiding the window */ }
        }

        /// <summary>
        /// Restore saved window position/size. Validates that the position is on a connected monitor.
        /// </summary>
        private void RestoreWindowState()
        {
            try
            {
                var settings = new Services.SettingsService();
                var state = settings.LoadWindowState();
                if (state == null) return;

                // Always open centered at the default size (WindowStartupLocation=CenterScreen
                // in XAML); only the maximized flag carries over from the last session.
                var (_, _, _, _, isMaximized) = state.Value;
                if (isMaximized)
                {
                    WindowState = WindowState.Maximized;
                }
            }
            catch
            {
                // If restore fails, just use default position/size
            }
        }

        /// <summary>
        /// The default size (1220×870) is taller than the screen on common setups, such as
        /// 1366×768, or 1920×1080 at 125% scaling. Centered, its title bar then sits above the
        /// screen and the window can't be moved. Shrink it to the work area (not below the minimum).
        /// </summary>
        private void FitToWorkArea()
        {
            var area = SystemParameters.WorkArea;
            if (Height > area.Height) Height = Math.Max(MinHeight, area.Height);
            if (Width > area.Width) Width = Math.Max(MinWidth, area.Width);
        }

        /// <summary>
        /// Save current window position/size to settings.
        /// Uses RestoreBounds when maximized to preserve the normal-state dimensions.
        /// </summary>
        private void SaveWindowState()
        {
            try
            {
                var settings = new Services.SettingsService();
                bool isMaximized = WindowState == WindowState.Maximized;

                // When maximized, use RestoreBounds to get the "normal" position/size
                var bounds = isMaximized ? RestoreBounds : new Rect(Left, Top, Width, Height);
                settings.SaveWindowState(bounds.Left, bounds.Top, bounds.Width, bounds.Height, isMaximized);
            }
            catch
            {
                // Ignore save errors
            }
        }

        /// <summary>
        /// Handle system session events (lock/unlock) - pause/resume services to prevent timer drift
        /// </summary>
        private void OnSystemSessionSwitch(object sender, SessionSwitchEventArgs e)
        {
            switch (e.Reason)
            {
                case SessionSwitchReason.SessionLock:
                case SessionSwitchReason.SessionLogoff:
                case SessionSwitchReason.ConsoleDisconnect:
                case SessionSwitchReason.RemoteDisconnect:
                    // Screen locked - stop timers to prevent drift/unexpected notifications
                    _breakReminderService?.Stop();
                    _windDownService?.Stop();
                    System.Diagnostics.Debug.WriteLine("[System] Session locked - services paused");
                    break;

                case SessionSwitchReason.SessionUnlock:
                case SessionSwitchReason.SessionLogon:
                case SessionSwitchReason.ConsoleConnect:
                case SessionSwitchReason.RemoteConnect:
                    // Screen unlocked - restart services (preserving state)
                    _breakReminderService?.Start(resetState: false);
                    _windDownService?.Start(resetNotification: false);
                    System.Diagnostics.Debug.WriteLine("[System] Session unlocked - services resumed");
                    break;
            }
        }

        /// <summary>
        /// Handle a system clock or timezone change. Usage buckets are keyed by local date, so a
        /// mid-session jump would otherwise split one activity across day buckets. Force both
        /// trackers to close and restart their current segments at the new wall-clock time.
        /// </summary>
        private void OnSystemTimeChanged(object? sender, EventArgs e)
        {
            try
            {
                var app = System.Windows.Application.Current as App;
                app?.ScreenTracker?.HandleTimeChanged();
                app?.AppTracker?.FlushCurrentSession();
                app?.SoundExposureMgr?.FlushCurrentSession();
                Services.LogService.Info("System time changed - tracker segments flushed");
            }
            catch (Exception ex)
            {
                Services.LogService.Warning($"Time-change flush error: {ex.Message}");
            }
        }

        /// <summary>
        /// Handle power mode changes (sleep/resume) - pause/resume services
        /// </summary>
        private void OnSystemPowerModeChanged(object sender, PowerModeChangedEventArgs e)
        {
            switch (e.Mode)
            {
                case PowerModes.Suspend:
                    // PC sleeping - stop timers
                    _breakReminderService?.Stop();
                    _windDownService?.Stop();
                    System.Diagnostics.Debug.WriteLine("[System] Power suspend - services paused");
                    break;

                case PowerModes.Resume:
                    // PC waking - restart services (preserving state)
                    _breakReminderService?.Start(resetState: false);
                    _windDownService?.Start(resetNotification: false);
                    System.Diagnostics.Debug.WriteLine("[System] Power resume - services resumed");
                    break;
            }
        }

        #endregion

        #region Navigation

        /// <summary>
        /// Switch the hosted view, retint the whole window to the section accent,
        /// and update the top-bar title/subtitle.
        /// </summary>
        private void NavigateTo(System.Windows.Controls.UserControl view,
                                System.Windows.Controls.Primitives.ToggleButton railItem,
                                string section, string title, string subtitle)
        {
            railItem.IsChecked = true;
            Services.ThemeService.SetSection(section);
            if (TitleText != null) TitleText.Text = title;
            if (SubtitleText != null) SubtitleText.Text = subtitle;
            // Tracking pill is hidden on Settings/Help (matches the Pulse design).
            if (TrackingPill != null)
                TrackingPill.Visibility = (section is "Settings" or "Help")
                    ? Visibility.Collapsed : Visibility.Visible;
            NavigateWithTransition(view);
        }

        // Cap + center the top bar to ~1080 so it aligns with the centered content at any width.
        private void TopBarBorder_SizeChanged(object sender, SizeChangedEventArgs e)
        {
            // Cap the title band to the same 1080 centered column as the page content so the
            // title aligns with it. The window chrome (theme/Private/min-max-close) is pinned
            // to the right corner separately and is unaffected by this cap.
            var inner = e.NewSize.Width - TopBarBorder.Padding.Left - TopBarBorder.Padding.Right;
            TitleBand.Width = System.Math.Min(System.Math.Max(inner, 0), 1080);
        }

        /// <summary>Time-of-day greeting used as the dashboard page title.</summary>
        private static string Greeting()
        {
            var h = DateTime.Now.Hour;
            return h < 12 ? Loc.Get("Shell_GoodMorning") : h < 18 ? Loc.Get("Shell_GoodAfternoon") : Loc.Get("Shell_GoodEvening");
        }

        /// <summary>Dashboard subtitle, e.g. "Wednesday, May 30 · your day at a glance."</summary>
        private static string TodaySubtitle()
            => Loc.Format("Shell_TodaySubtitle", DateTime.Now);

        /// <summary>
        /// Navigate to a new view with a fade transition animation.
        /// </summary>
        private void NavigateWithTransition(object newContent)
        {
            // Skip if already on this page
            if (MainContent.Content == newContent) return;

            try
            {
                if (TryFindResource("PageFadeIn") is Storyboard fadeIn)
                {
                    MainContent.Opacity = 0;
                    MainContent.Content = newContent;
                    fadeIn.Begin(MainContent);
                }
                else
                {
                    MainContent.Content = newContent;
                    MainContent.Opacity = 1;
                }
            }
            catch
            {
                MainContent.Content = newContent;
                MainContent.Opacity = 1;
            }
        }

        private void Dashboard_Click(object? sender, RoutedEventArgs e)
            => NavigateTo(_dashboardView, NavDashboard, "Dashboard", Greeting(), TodaySubtitle());

        private void ScreenTime_Click(object? sender, RoutedEventArgs e)
            => NavigateTo(_screenView, NavScreen, "Screentime", Loc.Get("Shell_ScreenTimeTitle"), Loc.Get("Shell_ScreenTimeSubtitle"));

        private void Sound_Click(object? sender, RoutedEventArgs e)
            => NavigateTo(_soundView, NavSound, "Sound", Loc.Get("Common_Hearing2"), Loc.Get("Shell_HearingSubtitle"));

        private void AppUsage_Click(object? sender, RoutedEventArgs e)
            => NavigateTo(_appUsageView, NavApps, "Appusage", Loc.Get("Shell_AppUsageTitle"), Loc.Get("Shell_AppUsageSubtitle"));

        private void Focus_Click(object? sender, RoutedEventArgs e)
            => NavigateTo(_focusView, NavFocus, "Focus", Loc.Get("Common_Focus"), Loc.Get("Shell_FocusSubtitle"));

        private void Limits_Click(object? sender, RoutedEventArgs e)
            => NavigateTo(_limitsView, NavLimits, "Limits", Loc.Get("Shell_Limits"), Loc.Get("Shell_LimitsSubtitle"));

        private void Reports_Click(object? sender, RoutedEventArgs e)
            => NavigateTo(_reportsView, NavReports, "Weekly", Loc.Get("Common_Insights"), Loc.Get("Shell_InsightsSubtitle"));

        private void Help_Click(object? sender, RoutedEventArgs e)
            => NavigateTo(_helpView, NavHelp, "Help", Loc.Get("Shell_Help"), Loc.Get("Shell_HelpSubtitle"));

        private void Settings_Click(object? sender, RoutedEventArgs e)
            => NavigateTo(_settingsView, NavSettings, "Settings", Loc.Get("Common_Settings"), Loc.Get("Shell_SettingsSubtitle"));

        private void Exit_Click(object? sender, RoutedEventArgs e)
        {
            ExitApplication();
        }

        // Public navigation entry points used by in-view links/cards.
        public void NavigateToDashboard() => Dashboard_Click(null, new RoutedEventArgs());
        public void NavigateToScreenTime() => ScreenTime_Click(null, new RoutedEventArgs());
        public void NavigateToSound() => Sound_Click(null, new RoutedEventArgs());
        public void NavigateToAppUsage() => AppUsage_Click(null, new RoutedEventArgs());
        public void NavigateToFocus() => Focus_Click(null, new RoutedEventArgs());
        public void NavigateToLimits() => Limits_Click(null, new RoutedEventArgs());
        public void NavigateToReports() => Reports_Click(null, new RoutedEventArgs());
        public void NavigateToSettings() => Settings_Click(null, new RoutedEventArgs());
        public void NavigateToHelp() => Help_Click(null, new RoutedEventArgs());

        /// <summary>
        /// Toggle between the light and dark Pulse palettes from the top bar.
        /// </summary>
        private void ThemeToggle_Click(object sender, RoutedEventArgs e)
        {
            var ts = new Services.ThemeService();
            var next = IsEffectiveDark(ts) ? ViewModels.AppTheme.Light : ViewModels.AppTheme.Dark;
            ts.ApplyTheme(next);
            ts.Save(next);
            RefreshThemeToggleIcon();
        }

        private void RefreshThemeToggleIcon()
        {
            var ts = new Services.ThemeService();
            bool isDark = IsEffectiveDark(ts);
            ThemeToggleIcon.Kind = isDark ? PackIconKind.WeatherSunny : PackIconKind.WeatherNight;
            ThemeToggleButton.ToolTip = isDark ? Loc.Get("Shell_SwitchToLightTheme") : Loc.Get("Shell_SwitchToDarkTheme");
        }

        private static bool IsEffectiveDark(Services.ThemeService ts)
        {
            return ts.Load() switch
            {
                ViewModels.AppTheme.Light => false,
                ViewModels.AppTheme.Dark => true,
                _ => ts.IsSystemInDarkMode()
            };
        }

        /// <summary>
        /// Show the privacy/welcome screen (called from Settings "View privacy info" link).
        /// </summary>
        public void ShowPrivacyInfo()
        {
            var welcomeView = new WelcomeView();
            welcomeView.Completed += () => NavigateWithTransition(_settingsView);
            MainContent.Content = welcomeView;
        }

        #endregion
    }
}
