# Icons

The icons in this folder were drawn for DB Viewer and are covered by the
project's MIT licence. No artwork from any other
project is used; see request 4 in `docs/Additional_Feature_Requests.txt`.

- `src/*.svg`: the sources, drawn by hand on a 16×16 grid.
- `*.png`: the 32×32 renderings that are embedded in the binary
  (see `src/gui/icons.rs`).
- `src/app_icon.svg`: the application icon, drawn on a 128×128 grid. It is
  installed as the desktop icon (`packaging/install.sh`), and
  `app_icon.png` (256×256) is the window icon embedded in the binary;
  `app_icon.ico` (16 to 256 pixels) is the icon of the Windows .exe files
  (embedded by `build.rs`).

After changing an SVG file, render the PNG files again from the project
folder:

```sh
for f in images/src/*.svg; do
  n=$(basename "$f" .svg)
  [ "$n" = app_icon ] && continue   # rendered at 256×256 below
  magick -background none -density 192 "RSVG:$f" -resize 32x32 -strip "PNG32:images/$n.png"
done
magick -background none -density 192 "RSVG:images/src/app_icon.svg" -resize 256x256 -strip "PNG32:images/app_icon.png"
magick -background none -density 384 "RSVG:images/src/app_icon.svg" -define icon:auto-resize=256,128,64,48,32,24,16 images/app_icon.ico
```

To add an icon, draw its SVG file, render it, and add a line to the
`icons!` list in `src/gui/icons.rs`.
