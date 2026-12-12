using digital_wellbeing_app.Services;
using Xunit;

namespace digital_wellbeing_app.Tests.Services
{
    public class UpdateServiceTests
    {
        [Fact]
        public void Constructor_InDevelopmentBuild_DoesNotRequireVelopackLocator()
        {
            var service = new UpdateService();
            Assert.True(service.IsAvailable || !string.IsNullOrWhiteSpace(service.UnavailableReason));
        }

        [Theory]
        [InlineData(null, "C:\\feed")]
        [InlineData("", "C:\\feed")]
        [InlineData("0", "C:\\feed")]
        [InlineData("1", null)]
        [InlineData("1", " ")]
        public void TestFeed_IsIgnoredUnlessTestModeAndFeedAreBothSet(string? mode, string? feed)
            => Assert.IsType<Velopack.Sources.GithubSource>(UpdateService.CreateSource(mode, feed));

        [Fact]
        public void TestFeed_IsUsedInTestMode()
            => Assert.IsType<Velopack.Sources.SimpleFileSource>(
                UpdateService.CreateSource("1", System.IO.Path.GetTempPath()));
    }
}
