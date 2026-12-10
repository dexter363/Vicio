namespace Victory.Launcher;

public static class GraphicsOptions
{
    public static readonly IReadOnlyList<GraphicsOption> All =
    [
        new("VICTORY_MENU_DLSS", "DLSS", "Upscaling and frame generation", "choice", [new("quality", "Quality"), new("balanced", "Balanced"), new("performance", "Performance"), new("dlaa", "DLAA (Native)"), new("off", "Off")], Live: false),
        new("VICTORY_MENU_FRAMEGEN", "Frame Generation", "Upscaling and frame generation", "choice", [new("0", "Off"), new("2", "2X"), new("3", "3X"), new("4", "4X"), new("5", "5X"), new("6", "6X (Most)")], Live: false),
        new("VICTORY_MENU_FG_TYPE", "Frame Gen Type", "Upscaling and frame generation", "choice", [new("auto", "Auto"), new("dlss", "DLSS"), new("fsr", "FSR 3 (Older Cards)")], Live: false),
        new("VICTORY_MFG_UNLOCKER", "MFG Unlocker (Mod, RTX 20/30)", "Upscaling and frame generation", "toggle", [new("", "Off"), new("1", "On")], Live: false),
        new("VICTORY_MENU_FPS", "Frame Rate Cap", "Rendering", "choice", [new("1000", "None"), new("120", "120"), new("60", "60"), new("30", "30 (The Game)")], Live: false),
        new("VICTORY_FPS_LINE", "FPS At The Top", "Diagnostics", "toggle", [new("1", "On"), new("0", "Off")], Live: true),
        new("VICTORY_PERF_GRAPH", "Frame Time Graph", "Diagnostics", "toggle", [new("1", "On"), new("0", "Off")], Live: true),
        new("VICTORY_PANEL", "Stats Panel (F3)", "Diagnostics", "toggle", [new("0", "Off"), new("1", "On")], Live: true),
        new("VICTORY_STACK_REPLAY", "Thread Stacks Hud", "Diagnostics", "toggle", [new("", "Off"), new("1", "On")], Live: true),
        new("VICTORY_HITCH_SNAPSHOTS", "Hitch Auto Capture", "Diagnostics", "toggle", [new("", "Off"), new("1", "On")], Live: true),
        new("VICTORY_PANIC_CAPTURE", "Panic Capture (F11)", "Diagnostics", "toggle", [new("", "Off"), new("1", "On")], Live: true),
        new("VICTORY_PIPELINE_WAIT_MS", "New Shader Draw Wait (Ms)", "Rendering", "slider", [new("30", "30 (Brief Pop-In)"), new("0", "0 (Most Pop-In)"), new("100", "100"), new("500", "500 (Hitches)")], Minimum: 0, Maximum: 500, Step: 1, Unit: "ms", Live: true),
        new("VICTORY_FULLSCREEN", "Fullscreen (No Border)", "Rendering", "toggle", [new("", "Off"), new("1", "On")], Live: true),
        new("VICTORY_MOUSE_CAPTURE", "Mouse Capture", "Input", "toggle", [new("1", "On"), new("0", "Off")], Live: true),
        new("VICTORY_IME_ENGLISH", "English Keyboard", "Input", "toggle", [new("", "Off"), new("1", "On")], Live: false),
        new("VICTORY_MENU_CONSOLE", "Rendering preset", "Rendering", "choice", [new("series-x", "Series X"), new("series-s", "Series S (Faster)")], Live: false),
        new("VICTORY_MENU_RES", "Output resolution", "Rendering", "choice", [new("1440", "2560X1440"), new("1080to1440", "1080P To 1440P"), new("4k", "3840X2160")], Live: false),
        new("VICTORY_DLSS_PRESET", "DLSS Model", "Upscaling and frame generation", "choice", [new("", "Default"), new("k", "K"), new("j", "J"), new("m", "M"), new("l", "L")], Live: false),
        new("VICTORY_AMBIENT", "Light Estimate", "Rendering", "slider", [new("0.8", "0.8"), new("1", "1"), new("0.5", "0.5"), new("", "Off")], Minimum: 0, Maximum: 2, Step: 0.05, Unit: "", Live: true),
        new("VICTORY_AMBIENT_SPECULAR", "Reflection Estimate", "Rendering", "toggle", [new("1", "On"), new("", "Off")], Live: true),
        new("VICTORY_AMBIENT_AIR", "Fog Cap", "Rendering", "slider", [new("1.5", "1.5"), new("1", "1"), new("2", "2"), new("", "None")], Minimum: 0, Maximum: 5, Step: 0.05, Unit: "", Live: true),
        new("VICTORY_BVH_BUILDER", "Ray Tracing (Slow, Broken)", "Rendering", "toggle", [new("", "Off"), new("1", "On")], Live: false),
        new("VICTORY_WATER_LIGHT", "Water Light", "Rendering", "toggle", [new("", "Off (No Dark Blocks)"), new("1", "On (Green, Dark Blocks)")], Live: false),
        new("VICTORY_LEAVE_OUT", "Heat Haze And Decal Defrag", "Rendering", "choice", [new("02384a60fda6f2d0,731a39171b568298", "Left Out"), new("", "Run (Slower, Smears)")], Live: false),
        new("VICTORY_EARLY_DEPTH", "Early Depth Test", "Rendering", "toggle", [new("1", "On"), new("", "Off")], Live: false),
        new("VICTORY_WC_NO_BACK", "Skip Big Copy-Backs", "Rendering", "toggle", [new("1", "On"), new("", "Off")], Live: false),
        new("VICTORY_SOFT_VIEWS", "Soft Views (No Cut Freezes)", "Advanced", "choice", [new("copies", "On"), new("", "Off")], Live: false),
        new("VICTORY_TEXTURE_NO_WAIT", "Texture No Wait", "Advanced", "toggle", [new("1", "On"), new("", "Off")], Live: false),
        new("VICTORY_RELAY", "Relay (Speed, Triangles)", "Advanced", "choice", [new("2", "2"), new("1", "1"), new("0", "0 Off")], Live: false),
        new("VICTORY_CARD_STEPS", "Card Steps", "Advanced", "choice", [new("2", "2"), new("1", "1"), new("0", "0 Off")], Live: false),
        new("VICTORY_INDIRECT_BATCH", "Indirect Batch", "Advanced", "choice", [new("2", "2"), new("1", "1"), new("0", "0 Off")], Live: false),
        new("VICTORY_CARD_BUFFERS_MIN_KB", "Card Compares From (KB)", "Advanced", "choice", [new("64", "64"), new("1024", "1024")], Live: false),
        new("VICTORY_PORT_CONSTANTS", "Constants Heap In Place", "Advanced", "toggle", [new("", "Off"), new("1", "On")], Live: false),
    ];
}
