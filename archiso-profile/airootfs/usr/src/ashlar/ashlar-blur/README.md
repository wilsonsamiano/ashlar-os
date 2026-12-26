Wayfire 0.11.0's own `blur` plugin (MIT, see LICENSE) with one fix: on a screen turned to portrait, Wayfire drew
every blurred window with the landscape shape, squeezed and away from where it takes touches. The fix is
`rotated_projection()` in `blur-base.cpp`. Only the kawase method is kept. It reads the usual `[blur]` section of
wayfire.ini. Go back to the stock `blur` plugin once Wayfire's
`render_target_aligned_orthographic_projection()` handles rotated screens.
