using LazyPrint.Core;

namespace LazyPrint.App;

// The presets the user saved. Twin of Sources/LazyPrintKit/App/AppState+Presets.swift.
public sealed partial class AppViewModel
{
    /// <summary>The preset's menu item is checked: it was the last applied and the settings still have its options.</summary>
    public bool IsCurrent(UserPreset preset) =>
        AppliedPreset is { } applied && UserPresets.Same(applied, preset.Name) && UserPresets.Matches(preset, Settings);

    /// <summary>
    /// Keeps the current options as a preset. <see cref="PresetNameCheck.Exists"/> means a preset of that name is there and
    /// <paramref name="replace"/> was not set, so nothing was saved; Empty and BuiltIn refuse the name. Ok saved it, and it is the one applied.
    /// </summary>
    public PresetNameCheck SavePreset(string name, bool replace = false) =>
        Enum.Parse<PresetNameCheck>(_host.Act(core => core.SavePreset(name, replace)));

    /// <summary>
    /// Sets the preset's options; documents, range and copies stay, and the printer's own paper, sides, color and quality
    /// are replaced by the preset's (and kept for it, as any change is).
    /// </summary>
    public void ApplyPreset(string name) => _host.Act(core => core.ApplyPreset(name));

    /// <summary>Exists and the other refusals leave the preset as it was.</summary>
    public PresetNameCheck RenamePreset(string name, string newName) =>
        Enum.Parse<PresetNameCheck>(_host.Act(core => core.RenamePreset(name, newName)));

    public void DeletePreset(string name) => _host.Act(core => core.DeletePreset(name));
}
