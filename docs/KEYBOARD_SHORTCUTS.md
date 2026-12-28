# Frontier SP500 Keyboard Shortcuts

**SP500 Native** mirrors the authentic **Fujifilm Frontier SP500 ANSI keyboard layout** so operators familiar with Frontier labs can grade, navigate, frame-shift, and confirm rolls without reaching for the mouse.

| Key | Action |
|---|---|
| `Enter` / `NumpadEnter` | Confirm current frame & advance (1-Up Loupe), confirm 6-frame batch (6-Up Light Table), or lock Frame 1 in manual alignment mode |
| `Space` | **PASS / Undo PASS** — toggle skip (reversible until scanner passes frame; with Sharp preview a skipped frame can still be scanned while the film is in; holding the key skips one frame only) in 1-Up Loupe; stage/unstage PASS in 6-Up Light Table |
| `Shift+Space` / `F9` | Toggle staged PASS on current 6-frame page (6-Up) / **ALL PASS** remaining frames (1-Up & `F9`) |
| `X` / `C` (`Shift+X` / `Shift+C`) | Fine frame shift `±0.10 mm` (`±0.50 mm` with `Shift`) |
| `Z` / `V` (`Shift+Z` / `Shift+V`) | Coarse frame shift `±1.00 mm` (`±2.00 mm` with `Shift`) |
| `F2` / `[` `]` | Rotate current frame 90° CW (`F2` / `]`) or 90° CCW (`[`) |
| `F3` / `W` | Jump to waiting / next unconfirmed frame |
| `F4` | Auto Correction — reset CMYD + Frontier Look/Tone to defaults |
| `F5` / `Alt+F5` (`⌥+F5`) | Cycle Hyper-Sharpness / Cycle Monotone (`Off → B&W → Sepia1 → Sepia2`) |
| `F6` / `F12` | Toggle 6-Up Light Table ↔ 1-Frame Loupe (`G` / `L` aliases) |
| `F` | Full screen: only the picture. Move the pointer to the right edge for the adjustments. `F` or `Esc` goes back |
| `F7` | Apply current frame's full grade to all remaining frames |
| `Shift+F2` / `F8` | Rotate **all remaining** unconfirmed frames 90° CW (`Shift+F8` = CCW) |
| `F10` / Hold `\` | Before / After neutral compare |
| `F11` | Cycle Tone Curve preset |
| `4/7`, `5/8`, `6/9`, `3/1`, `2` | Frontier CMYD keypad (Top row & Numpad: Cyan ±, Magenta ±, Yellow ±, Density ±, Density = 0) |
| `0` / `Backspace` / `R` | Reset CMYD neutral |
| `N` | Pick neutral: click a spot that should be gray or white (`Esc` cancels) |
| `←` `→` `↑` `↓` / `Tab` | Navigate frames |
| `S` / `K` / `` ` `` / `?` | Split Curtain / Clipping Overlay / Diagnostics Drawer / Shortcuts Help |
| `Ctrl` `+` / `Ctrl` `-` (`⌘` `+` / `⌘` `-` on macOS) | Zoom in / out in the Loupe, one step at a time, from a tenth of Fit up to 4× Fit (or 200% if larger). Drag to move around |
| `Alt` + scroll (`⌥ Option` + scroll on macOS) | Zoom the Loupe in / out around the pointer |
| `Enter` / `Esc` while rescanning a frame | Scan it again at the new position / keep the old scan. `Z` `X` `C` `V` nudge it |
| `Ctrl` `0` (`⌘` `0` on macOS) | Reset the Loupe to Fit, centred |
| `Ctrl+Z` (`⌘Z` on macOS) | Undo the last adjustment (CMYD, Look & Tone, curves, rotation; one slider drag is one step). Not for frame position or confirmed frames |
| `Ctrl+Shift+Z` (`⌘⇧Z` on macOS) | Redo what was just undone, one step at a time, until you make a new adjustment |
| `Ctrl+C` / `Ctrl+V` (`⌘C` / `⌘V` on macOS) | Copy & paste current frame grade |

## Tips

- **Hold Grading:** Toggle **Hold** in the Inspector to immediately apply the current frame's CMY/D adjustment to all subsequent editable frames and keep them live-coupled while you continue adjusting. Turning **Hold** off resets CMY/D on the current frame and all subsequent editable frames to `(0, 0, 0, 0)` per SP500 manual §10.10.
- **macOS Function Keys:** If macOS intercepts `F3`, `F11`, or `F12` for Mission Control or volume, hold `Fn`, enable *"Use F1, F2, etc. keys as standard function keys"* in *System Settings → Keyboard*, or use the single-key aliases `W`, `G`, `\`, and `[` / `]`.
- **Keyboard Lock to Preview:** Arrow keys, `Space`, and `Enter` remain bound to frame navigation and confirmation even after adjusting sliders or dropdowns in the side panel.
