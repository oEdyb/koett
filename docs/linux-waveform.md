# Linux recording waveform

Open **Settings → Look**, choose **Full** under **Pill**, then select a **Waveform**. The previews use the same landscape.

- **Mountains** makes the foreground rise with your voice. The other speaker raises a second range in meetings.
- **Bottom bars** draws bars up from the base of the landscape.
- **Centered bars** draws bars in both directions from the middle.

On both bar styles, warm tips indicate your voice and cool tips indicate the other speaker. If you speak at the same time, each bar takes the color of the louder speaker at that moment.

The choice applies the next time the pill appears for dictation or a meeting. Calm and Plain keep their own waveforms. Switching back to Full restores your selection.

Koett stores the choice in `window.json` under `pill_waveform`. The values are `mountains`, `bottom` and `centered`. Missing or unrecognized values use Mountains. The setting affects only the display.
