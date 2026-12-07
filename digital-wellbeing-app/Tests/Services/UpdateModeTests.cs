using System;
using System.IO;
using Xunit;
using digital_wellbeing_app.Models;
using digital_wellbeing_app.Services;

namespace digital_wellbeing_app.Tests.Services
{
    public class UpdateModeTests
    {
        private static readonly TimeSpan Day = TimeSpan.FromHours(24);

        [Theory]
        [InlineData(UpdateMode.Automatic)]
        [InlineData(UpdateMode.DownloadAndAsk)]
        public void FirstCheck_WaitsSixtySeconds_AlsoForSignInStarts(UpdateMode mode)
        {
            Assert.False(UpdateSchedule.IsCheckDue(mode, TimeSpan.FromSeconds(59), null));
            Assert.True(UpdateSchedule.IsCheckDue(mode, TimeSpan.FromSeconds(60), null));
        }

        [Theory]
        [InlineData(UpdateMode.Automatic)]
        [InlineData(UpdateMode.DownloadAndAsk)]
        public void NextChecks_RunEvery24Hours(UpdateMode mode)
        {
            var started = TimeSpan.FromDays(3);
            Assert.False(UpdateSchedule.IsCheckDue(mode, started, Day - TimeSpan.FromSeconds(1)));
            Assert.True(UpdateSchedule.IsCheckDue(mode, started, Day));
        }

        [Fact]
        public void OnlyWhenICheck_NeverChecksInTheBackground()
        {
            Assert.False(UpdateSchedule.IsCheckDue(UpdateMode.Manual, TimeSpan.FromDays(30), null));
            Assert.False(UpdateSchedule.IsCheckDue(UpdateMode.Manual, TimeSpan.FromDays(30), TimeSpan.FromDays(10)));
        }

        [Theory]
        [InlineData(UpdateMode.Automatic, true)]
        [InlineData(UpdateMode.DownloadAndAsk, false)]
        [InlineData(UpdateMode.Manual, false)]
        public void OnlyInstallAutomatically_InstallsAtStart(UpdateMode mode, bool expected)
            => Assert.Equal(expected, UpdateSchedule.InstallsOnStart(mode));

        [Fact]
        public void PeekUpdateMode_ReadsTheFileWithoutCreatingAnything_AndFallsBackToTheDefault()
        {
            var previous = SettingsService.FolderOverride;
            var folder = Path.Combine(Path.GetTempPath(), "PulseTest_" + Guid.NewGuid().ToString("N"));
            SettingsService.FolderOverride = folder;
            try
            {
                // No folder yet, as during an install hook: default mode, and nothing is created.
                Assert.Equal(UpdateMode.DownloadAndAsk, SettingsService.PeekUpdateMode());
                Assert.False(Directory.Exists(folder));

                Directory.CreateDirectory(folder);
                var file = Path.Combine(folder, "settings.json");
                File.WriteAllText(file, "{ not json");
                Assert.Equal(UpdateMode.DownloadAndAsk, SettingsService.PeekUpdateMode());

                File.WriteAllText(file, "{\"UpdateMode\":\"Automatic\"}");
                Assert.Equal(UpdateMode.Automatic, SettingsService.PeekUpdateMode());

                File.WriteAllText(file, "{\"UpdateMode\":\"Manual\"}");
                Assert.Equal(UpdateMode.Manual, SettingsService.PeekUpdateMode());
            }
            finally
            {
                SettingsService.FolderOverride = previous;
            }
        }

        [Fact]
        public void UpdateMode_DefaultsToDownloadAndAsk_AndRoundTrips()
        {
            var previous = SettingsService.FolderOverride;
            SettingsService.FolderOverride = Path.Combine(Path.GetTempPath(), "PulseTest_" + Guid.NewGuid().ToString("N"));
            try
            {
                var svc = new SettingsService();
                Assert.Equal(UpdateMode.DownloadAndAsk, svc.LoadUpdateMode());

                foreach (var mode in Enum.GetValues<UpdateMode>())
                {
                    svc.SaveUpdateMode(mode);
                    Assert.Equal(mode, new SettingsService().LoadUpdateMode());
                }
            }
            finally
            {
                SettingsService.FolderOverride = previous;
            }
        }
    }
}
