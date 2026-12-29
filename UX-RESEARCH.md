# Settings design study · kbd53 9.6

**Can someone fix their first mistyped word without reading a manual?**
A person who has just installed a keyboard utility needs to know whether
it is working, how to try it, which key they chose and how to undo a
mistake. Someone returning to change a rule needs a predictable route
back to the same place. These two tasks guided the redesign.

[Light appearance](docs/settings-light.png) · [Dark appearance](docs/settings-dark.png)
· [Try a correction](README.md#try-a-correction)

## Method and limits

We reviewed the running 9.5 window captures in Russian, English and German.
We compared the same tasks against six Dribbble projects and five Behance
case studies, including mouse and keyboard interaction, navigation at small
widths, and what happens when the service is paused. The table distinguishes
what is visible in the references from our own decisions. Some references
are concepts. We have no measurements from their users. These are design
hypotheses checked with rendered frames and repeatable input scenarios.
A moderated study would still be useful for discoverability.

All illustrations, icons inside the window and layouts are implemented
locally. The project includes no third-party screenshots. See the linked
projects for the original work.

## Comparative review

| Reference | What we observed | Decision for kbd53 |
| --- | --- | --- |
| [Sang · Vietnamese Keyboard](https://dribbble.com/shots/18528128-Vietnamese-Keyboard-macOS-app) | A keyboard utility with five labelled destinations, two aligned selectors, a shortcut row and a separate reset. The on/off decision is visible at the top. | Keep correction, keyboard layouts, rules, apps and system settings directly reachable. Give the service one predictable power control. Put stopping the service in System. |
| [Daniils · Native macOS Settings Screens](https://dribbble.com/shots/23970985-Native-macOS-Settings-Screens) | The same family of controls appears in grouped lists beside a sidebar and below a compact toolbar. Captions and selected values have independent columns. | Use a sidebar when the content has room. Switch to labelled tabs below 700 points. Keep the same reading order and preserve the draft on resize. |
| [Allen Wang · One Switch, Dark & Light](https://dribbble.com/shots/6255811-One-Switch-Dark-Light) | The alignment of the switches is identical in both themes. A separate directional mark indicates a transition to Settings. | Use a stable right edge for toggles. A downward chevron opens choices. A forward chevron opens a separate explanation and controls for changing case. |
| [Paulo Ferreira · A Shortcut Component](https://dribbble.com/shots/21205745-A-Shortcut-Component) | The designer describes two densities for shortcuts. An emphasized key belongs beside a primary action, and a short representation works better in a list. | Show physical key legends next to the example. In the shortcut list, use `2×` for two taps and `+` for a chord. Explicit left and right labels distinguish correction and undo. |
| [Alyssa X · Later](https://dribbble.com/shots/17549957-Later-Save-all-your-Mac-apps-for-later-with-one-click) | The menu shows a compact summary and adds the restore operation when a saved session exists. The key is shown beside the action. | Keep the status and pause position stable. Offer the actual undo shortcut in the test area when the service says undo is available. Preserve a clear route to Settings in the panel. |
| [Dmitry Sergushkin · Anatomy of a Confirmation Dialog](https://dribbble.com/shots/26550104-Anatomy-of-a-Confirmation-Dialog) | The title names the action. A short statement covers the consequence. The controls have distinct meanings. | Explain what stopping the background service does. For a draft, allow saving, discarding or staying. Escape keeps the work. A typed confirmation would be excessive here. |
| [OlegKo · Keyboard Controller Device Setting App](https://www.behance.net/gallery/184418895/Keyboard-Controller-Device-Setting-App) | Individual physical keys, chords and their results are shown separately in light and dark states. Advanced choices occupy their own area. | In a US–Russian example the G and П legends represent one physical position. The example uses the available keyboard maps. Leave manual pair filters behind an explicit disclosure. |
| [Mesrop Janoyan · Ignite VPN](https://www.behance.net/gallery/104626663/Ignite-VPN-macOS-App-Design) | A matrix of connected, waiting and disconnected states keeps the main action in the same part of a small window. Preferences line up names and values. | Reserve the same corner for Start, Pause and Resume. Surface required GNOME or macOS setup steps on first launch. A small status label with a dot uses far less room than a service gauge. |
| [Dimitry Novikov · CleanMyMac X](https://www.behance.net/gallery/141590791/CleanMyMac-X-Product-Design) | The main window has a single visual entry point beside the navigation. The menu bar view is a different, smaller set of operations. | Give the first screen one useful illustration and a working text field. Retain the platform menus. Extra usage charts would compete with the action people came to perform. |
| [Radu Cristian · Logbook Desktop App](https://www.behance.net/gallery/66789591/Logbook-Desktop-App) | Input is close to the top of the working area, with local controls around the list. Statistics have their own place. | Put the input test above preferences. Keep the correction count secondary and rule errors adjacent to the draft. Keep Save visible while scrolling. |
| [Jose Joe and Isra Kais Ali · Secure Wave VPN](https://www.behance.net/gallery/201366109/Secure-Wave-VPN-UI-UX-MAC-OS-Application) | Navigation has compact and expanded treatments. Settings rows distinguish labels, explanations and binary actions. | Label every destination at the minimum width. A book alone would be ambiguous for rules. Short controls keep a stable edge while Russian and German descriptions wrap. |

## Decisions against the old window

| Task | Friction observed in 9.5 | Design in 9.6 | How to check |
| --- | --- | --- | --- |
| Try a real fix | A small field below several unrelated controls relied on a placeholder as its only example. | A fixed example, a pair of physical key legends and a live single-line field are together at the top. | Type the proposed word, use the displayed action, undo, clear and type again. Test a profile without the Russian layout. |
| Change a shortcut | Four equally weighted choices competed with automatic settings. Selection case was a small link. | Three labelled rows show the active word, undo and case bindings. One menu chooses the word key. | Use a pointer and a keyboard. A key assigned to the other command cannot be chosen. |
| Change sections | Three destinations looked like incidental links. Navigation between editors went through the main window. | A consistent list of five destinations takes one activation from any clean editor. The pending indicator never reveals a word. | Navigate from Layouts to Rules, then leave a draft and try every outcome. |
| Recover from pause | A prominent blue Pause action also resembled the keyboard key labelled Pause. | The service button includes a playback symbol. The key has a physical outline. Resume carries the active emphasis. | Pause with a sample in progress and resume without losing the text. |
| Choose a keyboard | Short IDs such as `us` and `ru+mac` required prior knowledge. | The list pairs names with exact IDs and dictionary availability. Pair controls distinguish variants. | Check two variants of one language and a missing source. The UI language must not change the active keyboard. |
| Inspect system controls | Diagnostics and stopping the service were neighbouring links under routine preferences. | A dedicated page groups language, login, permissions, diagnostics and the confirmed stop action. | Open diagnostics, dismiss it, cancel Stop, and confirm the service is still active. |

## What the example guarantees

The daemon checks a small, fixed list of examples against its current
source, available dictionaries, configured pairs, rule policy and correction
mode. It uses the detector or the manual word planner. The status reply
contains an identifier. No part of the text being tested is sent to choose
the illustration. The choices include `ghbdtn → привет`, `руддщ → hello`,
`рфддщ → hallo`, `yeit → zeit` and `kezboard → keyboard`. Only a verified
direction is shown. With no suitable pair the UI still offers a live test.

The live field receives real keyboard events. It has no separate correction
engine. Previews in Layouts and Rules are deliberately different. They use
the current draft and cannot change the active keyboard or another app.
The illustrated example stays put during an edit even if the service changes
the active layout. Clear resets the field and its undo buffer.

## Implementation and review criteria

* The default client is 800 × 640 points. Below 700 points the sidebar
  becomes five text tabs. At 456 × 410 the page scrolls vertically. Section
  navigation, power and editor actions remain outside that scroll area.
* The window uses the unmodified Regular and SemiBold faces of
  [Inter 4.1](https://github.com/rsms/inter/releases/tag/v4.1), bundled under
  [the SIL Open Font License](bin/kbd53-ui/assets/inter/LICENSE.txt).
  Common metrics keep Cyrillic and Latin labels aligned on both platforms.
* The [GNOME switch guidance](https://developer.gnome.org/hig/patterns/controls/switches.html)
  informs our distinction between binary controls and read-only state.
  The [keyboard guidance](https://developer.gnome.org/hig/guidelines/keyboard.html)
  informs focus visibility and activation with Tab, Space and Enter.
* Check normal text against the [4.5:1 contrast reference](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html)
  in each theme. State labels must remain understandable without color.
  Treat visual checks as one part of accessibility testing.
* [Testing](TESTING.md) separates deterministic geometry and input checks,
  isolated Linux desktop runs, macOS cross-builds and the native test pass.
  A linked macOS binary alone cannot demonstrate VoiceOver, keyboard privacy
  prompts or how a Mac displays the settings window.

## What changed during evaluation

| Observation in the working app | Change and check |
| --- | --- |
| A placeholder disappeared with the first keystroke. In English, “Pause” could mean the keyboard key or the service control. | The instruction moves above the field. In the manual desktop test, typing the whole sample leaves it untouched and shows “Press the Pause key”. A real undo opportunity takes precedence over that hint. |
| An early version put the setup prompt back on the main screen whenever the service stopped. Apps also asked for a newer version when it had no connection. | Keep device setup in System. While stopped, Apps explains where to start the service. Only a connected service missing the picker gets the upgrade message. |
| In a 456 × 410 window the Stop button received keyboard focus below the bottom edge. A language list could stay open above the next focused switch. | Bring focused items into view. Leaving the first or last item in the language picker returns focus to the trigger. Test both directions, Escape, an actual language change and the Stop confirmation using AT-SPI on an isolated GNOME desktop. |
| A keyboard-only test passed while an actual click could block a picker. The toolkit reads pointer state on this path. | Resolve the click before taking the mutable input lock. Test separate pointer press and release frames as well as native desktop clicks. |
| The Russian save prompt sounded as if changing tabs would quit the app. | Identify the section being saved in the confirmation. The navigation item, page heading and prompt now share a localized title. Check every editor in all three languages. |
| Pale secondary labels and inactive switches were difficult to distinguish. | For the example caption the lower-contrast end of the gradient now gives 4.93:1 in light mode and 5.10:1 in dark mode. White text on the primary blue is 6.01:1. Tests also check the thumb and surrounding surface against both switch states at 3:1. These measurements cover the app's opaque colors. System menus and individual display settings can differ. |

### Tradeoffs to watch

* The old window used 516 × 632 points. The default now uses an additional
  284 points of width for persistent navigation, labels and aligned controls.
  At smaller widths the sidebar disappears. Users keep direct access to
  all five pages at the cost of more vertical scrolling.
* Changing a word shortcut takes two activations instead of one. In return,
  the screen always shows the current shortcut beside its action, and it
  can explain a key conflict without growing a permanent row of buttons.
* The example can show only a direction the current settings support.
  Someone with a less common layout might see the field without an example.
  The input still goes through the normal service.
* A follow-up study should start with an unfamiliar shortcut and no verbal
  instructions. Observe whether people correct the first word, undo it,
  differentiate keyboard Pause from service Pause, and recover a rule after
  attempting to leave its editor. Record assistance and mistakes per task
  before drawing conclusions about speed or discoverability.
