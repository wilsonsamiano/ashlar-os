Wayfire 0.11's own `decoration` plugin (MIT, see LICENSE) with AshlarOS's glass title bar and square
corner buttons. It frames every app that is not a GTK app, and reads the usual `[decoration]` section of
wayfire.ini. The look lives in `deco-theme.cpp` and matches the GTK title bars from `ashlar-theme`.

Different from Wayfire's: an app that asks to draw its own title bar (browsers, Electron apps) gets this
one anyway (`frame_for_everyone_t`), and its shadow is left out so that both line up. Small windows of
another window and splash screens stay without a frame.

An app that always draws window buttons of its own in its top right corner, with no setting to leave them
out, goes into `apps_with_own_buttons` in `deco-subsurface.cpp`: the corner is covered with the app's own
background (ArtCraft Launcher, Craft Anything).
