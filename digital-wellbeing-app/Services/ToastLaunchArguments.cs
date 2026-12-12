
namespace digital_wellbeing_app.Services
{
    /// <summary>
    /// The launch argument a toast carries: "key=value" pairs joined by ";", with "%", ";" and "=" escaped as
    /// "%25", "%3B" and "%3D". Pulse 2.5.0 wrote this format, and a toast it left in the Notification Center
    /// must still route after an update, so the format must not change.
    /// </summary>
    public static class ToastLaunchArguments
    {
        public static string Build(string key, string value) => Encode(key) + "=" + Encode(value);

        /// <summary>Returns the value of <paramref name="key"/>, or null when the argument does not carry it.</summary>
        public static string? Find(string? arguments, string key)
        {
            if (string.IsNullOrWhiteSpace(arguments)) return null;
            foreach (var pair in arguments.Split(';'))
            {
                var eq = pair.IndexOf('=');
                if (eq < 0) continue;
                if (Decode(pair[..eq]) == key) return Decode(pair[(eq + 1)..]);
            }
            return null;
        }

        private static string Encode(string s) => s.Replace("%", "%25").Replace(";", "%3B").Replace("=", "%3D");
        private static string Decode(string s) => s.Replace("%25", "%").Replace("%3B", ";").Replace("%3D", "=");
    }
}
