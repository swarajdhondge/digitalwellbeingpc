using Xunit;
using digital_wellbeing_app.Services;

namespace digital_wellbeing_app.Tests.Services
{
    public class NotificationRoutingTests
    {
        [Theory]
        [InlineData(NotificationRouting.Goal, NotificationTarget.Dashboard)]
        [InlineData(NotificationRouting.Limit, NotificationTarget.Limits)]
        [InlineData(NotificationRouting.WindDown, NotificationTarget.Settings)]
        [InlineData(NotificationRouting.Update, NotificationTarget.Settings)]
        [InlineData(NotificationRouting.Hearing, NotificationTarget.Sound)]
        [InlineData(NotificationRouting.Hint, NotificationTarget.ShowOnly)]
        [InlineData("something-else", NotificationTarget.ShowOnly)]
        [InlineData(null, NotificationTarget.ShowOnly)]
        public void Resolve_MapsAlertToPage(string? action, NotificationTarget expected)
            => Assert.Equal(expected, NotificationRouting.Resolve(action, false, false));

        [Fact]
        public void Break_OpensOverlayOnlyWhilePending()
        {
            Assert.Equal(NotificationTarget.BreakOverlay, NotificationRouting.Resolve(NotificationRouting.Break, true, false));
            Assert.Equal(NotificationTarget.ShowOnly, NotificationRouting.Resolve(NotificationRouting.Break, false, false));
        }

        [Fact]
        public void Focus_OpensOverlayOnlyWhileADistractionIsActive()
        {
            Assert.Equal(NotificationTarget.FocusOverlay, NotificationRouting.Resolve(NotificationRouting.Focus, false, true));
            Assert.Equal(NotificationTarget.ShowOnly, NotificationRouting.Resolve(NotificationRouting.Focus, false, false));
        }

        // What Pulse 2.5.0 wrote and Windows still holds in the Notification Center, and the IDs it derived.
        [Theory]
        [InlineData("action=goal", "action", "goal")]
        [InlineData("action=wind%3Bdown%3D1", "action", "wind;down=1")]
        [InlineData("a=1;action=limit", "action", "limit")]
        [InlineData("a=1", "action", null)]
        [InlineData("", "action", null)]
        public void LaunchArguments_ReadWhatTheOldLibraryWrote(string argument, string key, string? expected)
            => Assert.Equal(expected, ToastLaunchArguments.Find(argument, key));

        [Fact]
        public void LaunchArguments_RoundTripTheEscapedCharacters()
            => Assert.Equal("a;b=c%d", ToastLaunchArguments.Find(ToastLaunchArguments.Build("action", "a;b=c%d"), "action"));

        [Theory]
        [InlineData("plugins", "706C7567-696E-7300-0000-000000000000")]   // short name: its bytes
        [InlineData("velopack.DigitalWellbeingPC", "485A220F-97AB-1855-341B-057FA731CB4C")]   // the Setup.exe install, as 2.5.0 registered it
        public void ClassId_IsMadeFromTheAppId(string aumid, string expected)
            => Assert.Equal(expected, ToastService.GuidFromName(aumid));
    }
}
