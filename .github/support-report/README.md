# Broker support report

The broker support matrix as a PDF report, built by the `support-matrix` job of `test.yaml` and attached to each release. `docs/testing.md` describes what it holds and how to build it.

- `report.typ` is the Typst template. It reads the records `support-matrix --records` writes and checks them before it lays anything out.
- `fonts.sh` downloads the fonts the report is set in, Roboto, Audiowide and Iosevka, each pinned to one release and checked against its SHA-256. No font is kept in the repository.
- `assets/vela.png` is the Vela mark of the documentation site.
- `assets/icons/` holds the icons of the report, from Reicon 1.2.6 (the `reicon` npm package), under the MIT License in `LICENSE.txt`. Each is the SVG of one icon in one weight, with a 24 by 24 view box, drawn in `currentColor`, which the template sets.

The report keeps the style of the documentation site: Roboto for text, Audiowide for the Libra wordmark only, Iosevka for code, and the brand purples of the site's theme.
