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
