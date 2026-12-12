namespace digital_wellbeing_app.Models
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
}
