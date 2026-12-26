Side-by-side windows like iPadOS: flick to a half, spring motion, swapping, and a handle between two halves. It takes
the place of Wayfire's own `grid` plugin, answers to the same `grid/...` IPC calls, and reads the usual `[grid]` and
`[move]` sections of wayfire.ini.

`move-drag-interface.cpp` is Wayfire 0.11.0's own (MIT, see LICENSE). Arch ships it only as a static library without
any code in it, so it is compiled here. Take the matching file again when Wayfire is updated.
