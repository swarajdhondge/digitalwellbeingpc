using System;
using System.IO;
using digital_wellbeing_app.Services;
using Xunit;

namespace digital_wellbeing_app.Tests.Services
{
    /// <summary>Move of the data folder of versions before 2.1.0 ("Digital Wellbeing") to "Pulse", on temp folders.</summary>
    public class DataMigrationServiceTests : IDisposable
    {
        private readonly string _root = Path.Combine(Path.GetTempPath(), "pulse-migration-" + Guid.NewGuid().ToString("N"));
        private string Old => Path.Combine(_root, "Digital Wellbeing");
        private string New => Path.Combine(_root, "Pulse");

        public DataMigrationServiceTests() => Directory.CreateDirectory(_root);
        public void Dispose() => Directory.Delete(_root, true);

        private static void Write(string folder, string name, string text)
        {
            Directory.CreateDirectory(folder);
            File.WriteAllText(Path.Combine(folder, name), text);
        }

        [Fact]
        public void NewFolderMissing_MovesTheWholeFolder()
        {
            Write(Old, "digital_wellbeing.db", "old data");
            Write(Path.Combine(Old, "logs"), "a.log", "log");

            DataMigrationService.MigrateDataFolder(_root);

            Assert.False(Directory.Exists(Old));
            Assert.Equal("old data", File.ReadAllText(Path.Combine(New, "digital_wellbeing.db")));
            Assert.True(File.Exists(Path.Combine(New, "logs", "a.log")));
        }

        [Fact]
        public void NewFolderWithoutDatabase_GetsTheFilesOfTheOldFolder_WithoutOverwriting()
        {
            Write(Old, "digital_wellbeing.db", "old data");
            Write(Old, "settings.json", "old settings");
            Write(New, "settings.json", "new settings");
            Write(Path.Combine(New, "logs"), "new.log", "x");

            DataMigrationService.MigrateDataFolder(_root);

            Assert.Equal("old data", File.ReadAllText(Path.Combine(New, "digital_wellbeing.db")));
            Assert.Equal("new settings", File.ReadAllText(Path.Combine(New, "settings.json")));
            Assert.Equal("old settings", File.ReadAllText(Path.Combine(Old, "settings.json")));
            Assert.True(File.Exists(Path.Combine(New, "logs", "new.log")));
        }

        [Fact]
        public void BothFoldersHoldADatabase_ChangesNothing()
        {
            Write(Old, "digital_wellbeing.db", "old data");
            Write(New, "digital_wellbeing.db", "new data");

            var text = DataMigrationService.MigrateDataFolder(_root);

            Assert.Contains("both hold a database", text);
            Assert.Equal("old data", File.ReadAllText(Path.Combine(Old, "digital_wellbeing.db")));
            Assert.Equal("new data", File.ReadAllText(Path.Combine(New, "digital_wellbeing.db")));
        }
    }
}
