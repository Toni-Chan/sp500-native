# Frontier SP500 Keyboard Shortcuts

**SP500 Native** mirrors the authentic **Fujifilm Frontier SP500 ANSI keyboard layout** so operators familiar with Frontier labs can grade, navigate, frame-shift, and confirm rolls without reaching for the mouse.

| Key | Action |
|---|---|
| `Enter` / `NumpadEnter` | Confirm current frame & advance (or lock Frame 1 in manual alignment mode) |
| `Space` | **PASS** — skip current frame without fine-scanning or exporting |
| `Shift+Space` / `F9` | **ALL PASS** — skip all remaining unconfirmed frames |
| `Z` / `X` / `C` / `V` | Frame positioning shift (`Frame ◀◀` / `Micro ◀` / `Micro ▶` / `Frame ▶▶`) — shifts Frame 1 during alignment or individual frames non-destructively during grading |
| `F2` / `Shift+F2` | Rotate frame 90° CW / CCW (`[` / `]` aliases) |
| `F3` / `W` | Jump to waiting / next unconfirmed frame |
| `F4` | Auto Correction — reset CMYD + Frontier Look/Tone to defaults |
| `F5` / `Alt+F5` (`⌥+F5`) | Cycle Hyper-Sharpness / Cycle Monotone (`Off → B&W → Sepia1 → Sepia2`) |
| `F6` / `F12` | Toggle 6-Up Light Table ↔ 1-Frame Loupe (`G` / `L` aliases) |
| `F7` | Apply current frame's full grade to all remaining frames |
| `F8` / `Shift+F8` | Rotate all remaining unconfirmed frames 90° CW / CCW |
| `F10` / Hold `\` | Before / After neutral compare |
| `F11` | Cycle Tone Curve preset |
| `4/7`, `5/8`, `6/9`, `3/1`, `2` | Frontier CMYD keypad (Top row & Numpad: Cyan ±, Magenta ±, Yellow ±, Density ±, Density = 0) |
| `0` / `Backspace` / `R` | Reset CMYD neutral |
| `←` `→` `↑` `↓` / `Tab` | Navigate frames |
| `S` / `K` / `` ` `` / `?` | Split Curtain / Clipping Overlay / Diagnostics Drawer / Shortcuts Help |
| `Ctrl+C` / `Ctrl+V` (`⌘C` / `⌘V` on macOS) | Copy & paste current frame grade |

## Tips

- **Hold Grading:** Toggle **Hold** in the Inspector to immediately apply the current frame's CMY/D adjustment to all subsequent editable frames and keep them live-coupled while you continue adjusting. Turning **Hold** off decouples future edits without resetting already-adjusted frames.
- **macOS Function Keys:** If macOS intercepts `F3`, `F11`, or `F12` for Mission Control or volume, hold `Fn`, enable *"Use F1, F2, etc. keys as standard function keys"* in *System Settings → Keyboard*, or use the single-key aliases `W`, `G`, `\`, and `[` / `]`.
- **Keyboard Lock to Preview:** Arrow keys, `Space`, and `Enter` remain bound to frame navigation and confirmation even after adjusting sliders or dropdowns in the side panel.
