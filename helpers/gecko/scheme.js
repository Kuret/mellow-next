// The operating system's light or dark preference. This process runs headless
// or on a private display, so Gecko cannot find it out. The host writes the
// starting value to user.js. This pref also updates open documents.
function applyColorScheme(name) {
  if (name !== "Light" && name !== "Dark")
    throw new Error("Invalid color scheme.");
  Services.prefs.setIntPref(
    "layout.css.prefers-color-scheme.content-override",
    name === "Dark" ? 0 : 1,
  );
}
