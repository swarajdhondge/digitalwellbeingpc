using System.Threading.Tasks;
using digital_wellbeing_app.Helpers;
using Velopack;
using Velopack.Locators;
using Velopack.Sources;

namespace digital_wellbeing_app.Services
{
    /// <summary>
    /// Handles checking for and applying application updates via Velopack.
    /// </summary>
    public class UpdateService
    {
        private const string GitHubRepoUrl = "https://github.com/swarajdhondge/digitalwellbeingpc";
        private readonly UpdateManager? _updateManager;

        /// <summary>
        /// Test runs only: a local folder or web address to take updates from instead of GitHub.
        /// It needs both this variable and <c>PULSE_TEST_MODE=1</c> (see <see cref="TestNotifyRequest"/>).
        /// Only the test scripts set them, never Pulse or its installers.
        /// </summary>
        public const string TestFeedVariable = "PULSE_TEST_UPDATE_FEED";

        /// <summary>GitHub, unless a test run asks for its own feed.</summary>
        internal static IUpdateSource CreateSource(string? testMode, string? testFeed)
        {
            if (testMode != "1" || string.IsNullOrWhiteSpace(testFeed))
                return new GithubSource(GitHubRepoUrl, null, false);
            LogService.Info("Test mode: taking updates from the test feed");
            return System.IO.Directory.Exists(testFeed)
                ? new SimpleFileSource(new System.IO.DirectoryInfo(testFeed))
                : new SimpleWebSource(testFeed);
        }

        public UpdateService()
        {
            if (PackagedAppInfo.IsPackaged)
            {
                UnavailableReason = Loc.Get("Update_StoreManaged");
                return;
            }

            if (!VelopackLocator.IsCurrentSet)
            {
                UnavailableReason = Loc.Get("Update_DevBuild");
                return;
            }

            try
            {
                _updateManager = new UpdateManager(CreateSource(
                    System.Environment.GetEnvironmentVariable(TestNotifyRequest.ModeVariable),
                    System.Environment.GetEnvironmentVariable(TestFeedVariable)));
                if (!_updateManager.IsInstalled)
                {
                    _updateManager = null;
                    UnavailableReason = Loc.Get("Update_PortableBuild");
                }
            }
            catch (System.Exception ex)
            {
                UnavailableReason = Loc.Get("Update_InitFailed");
                LastError = ex.Message;
                LogService.Warning($"Updater initialization failed: {ex.Message}");
            }
        }

        public bool IsAvailable => _updateManager != null;
        public string? UnavailableReason { get; }
        public string? LastError { get; private set; }

        /// <summary>
        /// Gets the current application version.
        /// </summary>
        public string? CurrentVersion => _updateManager?.CurrentVersion?.ToString();

        /// <summary>
        /// Checks for updates and returns info if available.
        /// </summary>
        public async Task<UpdateInfo?> CheckForUpdatesAsync()
        {
            try
            {
                if (_updateManager == null) return null;
                LastError = null;
                return await _updateManager.CheckForUpdatesAsync();
            }
            catch (System.Exception ex)
            {
                LastError = ex.Message;
                LogService.Warning($"Update check failed: {ex.Message}");
                return null;
            }
        }

        /// <summary>
        /// Downloads and applies the update, then restarts the app.
        /// </summary>
        public async Task<bool> DownloadAndApplyAsync(UpdateInfo update)
        {
            try
            {
                if (_updateManager == null) return false;
                await _updateManager.DownloadUpdatesAsync(update);
                _updateManager.ApplyUpdatesAndRestart(update);
                return true;
            }
            catch
            {
                return false;
            }
        }

        /// <summary>Downloads the update and leaves it ready to apply. Never restarts or asks.</summary>
        public async Task<bool> DownloadAsync(UpdateInfo update)
        {
            try
            {
                if (_updateManager == null) return false;
                await _updateManager.DownloadUpdatesAsync(update);
                return true;
            }
            catch (System.Exception ex)
            {
                LastError = ex.Message;
                LogService.Warning($"Update download failed: {ex.Message}");
                return false;
            }
        }

        /// <summary>True once an update was handed to the updater, so Pulse does not hand it over twice.</summary>
        public static bool HandedToUpdater { get; private set; }

        /// <summary>The version of a downloaded update that waits for a restart, or null.</summary>
        public string? PendingVersion => _updateManager?.UpdatePendingRestart?.Version.ToString();

        /// <summary>
        /// Hands the downloaded update to the updater, which installs it once this process has
        /// exited. The caller must then exit Pulse itself so it saves its data first.
        /// </summary>
        public bool ApplyAfterExit(bool restart)
        {
            try
            {
                var pending = _updateManager?.UpdatePendingRestart;
                if (_updateManager == null || pending == null) return false;
                _updateManager.WaitExitThenApplyUpdates(pending, true, restart, System.Array.Empty<string>());
                HandedToUpdater = true;
                return true;
            }
            catch (System.Exception ex)
            {
                LogService.Warning($"Could not hand the update to the updater: {ex.Message}");
                return false;
            }
        }

        /// <summary>
        /// Convenience method: checks for update and prompts user.
        /// Returns true if an update was found and applied.
        /// </summary>
        public async Task<bool> CheckAndPromptUpdateAsync()
        {
            var update = await CheckForUpdatesAsync();
            if (update == null)
                return false;

            var result = System.Windows.MessageBox.Show(
                Loc.Format("Update_AvailablePrompt", update.TargetFullRelease.Version),
                Loc.Get("Update_AvailableTitle"),
                System.Windows.MessageBoxButton.YesNo,
                System.Windows.MessageBoxImage.Information);

            if (result == System.Windows.MessageBoxResult.Yes)
            {
                return await DownloadAndApplyAsync(update);
            }

            return false;
        }
    }
}
