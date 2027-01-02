# Tray icon assets

`bell.svg` and `bell-muted.svg` are the source artwork. Waynotice sends the
bundled 18 px, 32 px, and 48 px pixmaps to the system tray as white glyphs with
straight alpha in ARGB byte order. The desktop icon theme handles other named
notification icons.

After editing either SVG, use Python 3 and ImageMagick with its librsvg delegate
to regenerate the pixmaps from the repository root.

```sh
python3 scripts/generate-tray-assets.py
python3 scripts/generate-tray-assets.py --check
```

Commit the edited SVG and its regenerated pixmaps together.
