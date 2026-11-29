# Icons

The icons in this folder were drawn for DB Viewer and are covered by the
project's MIT licence. No artwork from any other
project is used; see request 4 in `docs/Additional_Feature_Requests.txt`.

- `src/*.svg`: the sources, drawn by hand on a 16×16 grid.
- `*.png`: the 32×32 renderings that are embedded in the binary
  (see `src/gui/icons.rs`).

After changing an SVG file, render the PNG files again from the project
folder:

```sh
for f in images/src/*.svg; do
  n=$(basename "$f" .svg)
  magick -background none -density 192 "RSVG:$f" -resize 32x32 -strip "PNG32:images/$n.png"
done
```

To add an icon, draw its SVG file, render it, and add a line to the
`icons!` list in `src/gui/icons.rs`.
