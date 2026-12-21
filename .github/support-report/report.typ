// The broker support matrix of Libra as a PDF: what the integration suite found each NGSI-LD broker
// to do, for one release. It reads the records `support-matrix --records` writes from the support
// reports of the broker jobs of one CI run, one per test and broker, made complete.
//
// Inputs: reports (the records file; a path that starts with / is taken from the project root),
// version (the release tag; empty or left out for a build of anything else), commit (its full hash),
// run (the id of the workflow run the reports come from) and repository (owner/name). The report
// is dated by the creation timestamp (SOURCE_DATE_EPOCH or --creation-timestamp), which CI sets to
// the time of the commit, and by today's date without one.

#let version = {
  let v = sys.inputs.at("version", default: "")
  if v == "" { "unreleased" } else { v }
}
#let commit = sys.inputs.at("commit", default: "")
#let run-id = sys.inputs.at("run", default: "")
#let repository = sys.inputs.at("repository", default: "vela-tools/libra")
#let reports = sys.inputs.at("reports", default: none)
#assert(reports != none, message: "--input reports=FILE names the records that support-matrix --records writes")
#let doc-id = "libra-broker-support-" + version
#let report-date = datetime.today().display("[day padding:none] [month repr:long] [year]")
#let github = "https://github.com/" + repository
#let run-url = if run-id != "" { github + "/actions/runs/" + run-id }
#let commit-url = if commit != "" { github + "/commit/" + commit }

// The colours of the documentation site: the brand purples of its theme, the darkest of them for
// headings, and its greys for text and rules.
#let brand = rgb("#7C3AED")
#let brand-dark = rgb("#5729A6")
#let brand-deep = rgb("#4B1AB0")
#let lavender = rgb("#DDD3FD")
#let ink = rgb("#1C1E21")
#let muted = rgb("#5F6670")
#let hairline = rgb("#DADDE1")
#let head-fill = rgb("#F4F0FD")

#let body-font = "Roboto"
#let mark-font = "Audiowide"
#let mono-font = "Iosevka"
#let mono-scale = 1.1
#let table-text = 8.6pt

// The statuses a test records, from best to worst, as the test harness defines them. Each has an
// icon whose shape tells it apart without its colour.
#let statuses = (
  supported: (
    label: "supported",
    icon: "check-circle-filled",
    ink: rgb("#15803D"),
    tint: rgb("#E5F4EA"),
    meaning: [The broker does what the test exercises, as the specification says, and Libra was verified end to end.],
  ),
  worked-around: (
    label: "worked around",
    icon: "bandage-2-filled",
    ink: rgb("#0F766E"),
    tint: rgb("#DFF3F1"),
    meaning: [The broker departs from the specification here and Libra makes up for it, so a caller gets what the specification says.],
  ),
  deviates: (
    label: "deviates",
    icon: "alert-triangle-filled",
    ink: rgb("#B45309"),
    tint: rgb("#FDF1DF"),
    meaning: [The broker departs from the specification here and a caller sees the departure. Libra was verified end to end.],
  ),
  unsupported: (
    label: "unsupported",
    icon: "minus-circle-filled",
    ink: rgb("#5B6B80"),
    tint: rgb("#ECEFF4"),
    meaning: [The broker lacks the feature. Libra was verified to pass the broker's refusal on, or to refuse the request itself.],
  ),
  untested: (
    label: "untested",
    icon: "help-circle-filled",
    ink: rgb("#0369A1"),
    tint: rgb("#E1F0FA"),
    meaning: [The test could not check Libra against this broker, for the reason it records.],
  ),
  failing: (
    label: "failing",
    icon: "x-circle-filled",
    ink: rgb("#B91C1C"),
    tint: rgb("#FBE7E7"),
    meaning: [The test failed.],
  ),
)
#let rank(s) = statuses.keys().position(k => k == s)

// The brokers the harness knows, in its order.
#let known = (scorpio: "Scorpio", stellio: "Stellio", orion-ld: "Orion-LD", andromeda: "Andromeda")

// --- Data -----------------------------------------------------------------------------------------

#let records = read(reports).split("\n").filter(l => l.trim() != "").map(l => json(bytes(l)))

// One record per test and broker, each naming a known broker and status. A test belongs to one
// group, and a broker's records name one version.
#let results = {
  let d = (:)
  let group-of = (:)
  for r in records {
    let at = r.broker + ": " + r.test
    assert(r.broker in known, message: at + ": unknown broker")
    assert(r.status in statuses, message: at + ": unknown status " + r.status)
    for n in r.notes { assert(n.status in statuses, message: at + ": a note with unknown status " + n.status) }
    let key = r.broker + " " + r.test
    assert(key not in d, message: at + ": recorded twice against one broker")
    assert(group-of.at(r.test, default: r.group) == r.group, message: r.test + ": in two groups")
    group-of.insert(r.test, r.group)
    d.insert(key, r)
  }
  d
}
#let result(b, test) = results.at(b.key + " " + test)

#let brokers = known.pairs().filter(((k, _)) => records.any(r => r.broker == k)).map(((k, title)) => {
  let own = records.filter(r => r.broker == k)
  let versions = own.map(r => r.version).dedup()
  assert(versions.len() == 1, message: k + ": the records of one broker name one version")
  (key: k, title: title, version: versions.first(), records: own)
})
#let groups = records.map(r => r.group).dedup().sorted().map(g => (
  name: g,
  tests: records.filter(r => r.group == g).map(r => r.test).dedup().sorted(key: t => t.split("::").last()),
))
// The report names a test by its function name, the last part of its path, so no two tests share
// one.
#{
  let seen = (:)
  for t in records.map(r => r.test).dedup() {
    let name = t.split("::").last()
    assert(name not in seen, message: name + ": named by " + seen.at(name, default: "") + " and " + t + "; the report names a test by its function name")
    seen.insert(name, t)
  }
}
// The records are complete, so every cell has a status: support-matrix --records adds a failing
// record for each test a broker's run lacks.
#for g in groups {
  for t in g.tests {
    for b in brokers {
      assert(b.key + " " + t in results, message: t + ": no record against " + b.title + "; the records are not those support-matrix --records writes")
    }
  }
}
#let test-count = groups.map(g => g.tests.len()).sum(default: 0)
#let tally(rs, s) = rs.filter(r => r.status == s).len()
#let departures(rs) = rs.filter(r => r.status != "supported")
#let worst(rs) = rs.map(r => r.status).sorted(key: rank).at(-1, default: none)
#let entry-label(b, test) = label("entry:" + b.key + ":" + test)

// --- Type and marks ---------------------------------------------------------------------------------

#let mono(body, ..style) = text(..((font: mono-font, size: 0.88em * mono-scale, ligatures: false, features: (calt: 0)) + style.named()), body)
#let eyebrow(body, fill: muted) = text(size: 7.2pt, weight: "medium", fill: fill, tracking: 0.08em, upper(body))
#let wordmark(size, fill) = text(font: mark-font, size: size, fill: fill, tracking: 0.01em, "Libra")
#let vela(height) = image("assets/vela.png", height: height, alt: "Vela")

// Text that names code in backticks, as the tests write their notes, with the code in mono. A piece
// of code never breaks across lines.
#let rich(s) = s.split("`").enumerate().map(((i, part)) => if calc.odd(i) { box(mono(part)) } else { part }).join()

// A label smaller than its line looks sunk on the baseline, so it is lifted to sit centred on the
// cap height of the text around it.
#let on-cap(body) = context {
  let outer = measure([H]).height
  let inner = measure(body).height
  box(baseline: (inner - outer) / 2, body)
}
// The same, for a cell aligned to the top of its row: a box as tall as the cap height holds the
// label centred in it, and the label reaches above and below the box without making its line
// taller, so the line sits at the height of the first lines of the cells beside it.
#let on-cap-flat(body) = context {
  let cap = measure([H]).height
  box(width: measure(body).width, height: cap, place(left + horizon, body))
}

// Icons are Reicon SVGs drawn in currentColor, recoloured here. One that carries meaning has alt
// text; one that only decorates a label is an artifact.
#let icon(name, fill: ink, size: 1em, alt: none) = {
  let svg = read("assets/icons/" + name + ".svg").replace("color=\"#000000\"", "color=\"" + fill.to-hex() + "\"")
  let img = image(bytes(svg), format: "svg", height: size, alt: alt)
  if alt == none { pdf.artifact(img) } else { img }
}
#let deco(name, fill: muted, size: 1.15em) = on-cap(icon(name, fill: fill, size: size))
#let mark(s, size: 1.2em) = {
  let st = statuses.at(s)
  on-cap(icon(st.icon, fill: st.ink, size: size, alt: st.label))
}

// A test's function name is a sentence in snake case, shown as one. Its module path is left out:
// no two tests share a function name, which finds the test in the repository.
#let words = (
  libra: "Libra", keycloak: "Keycloak", geojson: "GeoJSON", json: "JSON", jwt: "JWT", api: "API",
  iri: "IRI", http: "HTTP", id: "ID", post: "POST", put: "PUT", patch: "PATCH", scopeq: "scopeQ",
)
#let phrases = (("ngsi ld", "NGSI-LD"), ("ld JSON", "ld+json"), ("sys attrs", "sysAttrs"))
#let sentence(name) = {
  let s = name.split("_").map(w => words.at(w, default: w)).join(" ")
  for (from, to) in phrases { s = s.replace(from, to) }
  // release_1_0 is release 1.0.
  s = s.replace(regex("(\d) (\d)"), m => m.captures.at(0) + "." + m.captures.at(1))
  upper(s.first()) + s.slice(s.first().len())
}
#let test-cell(test) = sentence(test.split("::").last())

// --- Building blocks ----------------------------------------------------------------------------------

// A column label, and under it, for a broker, its version. Every label of a row sits at the top of
// its cell in one style, so the labels share a line whether or not a version follows.
#let th(body, al: left, sub: none, pad: 5pt) = table.cell(
  fill: head-fill,
  align: al + top,
  inset: (x: pad, y: 6.5pt),
  stack(
    spacing: 3.5pt,
    text(size: 7pt, weight: "medium", fill: brand-dark, tracking: 0.07em, upper(body)),
    ..if sub != none { (sub,) },
  ),
)
#let broker-head(b, pad: 5pt) = th(b.title, sub: mono(b.version, size: 6.8pt, fill: muted), pad: pad)
// A subheader row that opens a group inside a table. It never ends a page without its first row,
// and it does not repeat.
#let group-row(name, span, first: false) = table.header(
  level: 2,
  repeat: false,
  table.cell(colspan: span, inset: (x: 5pt, top: if first { 9pt } else { 14pt }, bottom: 6pt), text(size: 9.4pt, weight: "bold", fill: brand-deep, name)),
)

// The departures of some tests, worst first, each icon with its count. The rest are supported, so
// a cell without departures shows the supported mark alone, and the Tests column gives the total.
// The counts of a cell never break across lines.
#let counts(rs) = {
  let present = statuses.keys().slice(1).rev().filter(s => tally(rs, s) > 0)
  if present.len() == 0 { return mark("supported", size: 1.1em) }
  box(present.map(s => [#mark(s, size: 1.1em)#h(2pt)#text(weight: "bold", fill: statuses.at(s).ink, str(tally(rs, s)))]).join(h(5pt)))
}

// Label and value rows, each closed by a hairline.
#let form(..rows) = block(breakable: false, grid(
  columns: (42mm, 1fr),
  column-gutter: 5mm,
  inset: (y: 6.4pt),
  stroke: (bottom: 0.5pt + hairline),
  align: horizon,
  ..rows.pos().map(((ic, k, v)) => ([#deco(ic, fill: brand)#h(6pt)#eyebrow(k)], v)).flatten(),
))

// One broker at a glance: its tests supported out of all it ran, and a line for each other status
// it recorded, worst first.
#let broker-card(b) = {
  let rs = b.records
  let others = statuses.keys().slice(1).rev().filter(s => tally(rs, s) > 0)
  block(width: 100%, stroke: (top: 2pt + brand), inset: (top: 8pt), breakable: false)[
    #grid(
      columns: (auto, 1fr),
      column-gutter: 5pt,
      align: horizon,
      deco("server-outline", fill: brand, size: 1.25em),
      text(size: 10.5pt, weight: "bold", fill: brand-deep, b.title),
    )
    #v(-2pt)
    #mono(b.version, fill: muted, size: 8pt)
    #v(4pt)
    #text(size: 25pt, weight: "medium", fill: ink, number-width: "tabular", str(tally(rs, "supported")))#h(3pt)#text(size: 11pt, fill: muted)[\/ #rs.len()]
    #v(-4pt)
    #eyebrow[Supported]
    #v(5pt)
    #set text(size: 8.6pt)
    #if others.len() == 0 [
      #mark("supported")#h(4pt)#text(fill: statuses.supported.ink)[No departures]
    ] else {
      stack(spacing: 5pt, ..others.map(s => [#mark(s)#h(4pt)#text(weight: "bold", fill: statuses.at(s).ink, str(tally(rs, s)))#h(3pt)#statuses.at(s).label]))
    }
  ]
}

// The cover opens with a band of night sky in the brand purples, darkest at the top. Beside the
// title is the constellation Libra as a star chart draws it, its stars in the eight-rayed shape of
// the Vela mark, over a field of faint stars. The release details and the broker cards sit on white
// below it.

// The stars of the figure and two fainter ones near it, by name: right ascension (hours, minutes,
// seconds), declination (degrees) and visual magnitude, J2000. Zubeneschamali (β), Zubenelgenubi
// (α) and Brachium (σ) form a triangle. From β a line runs east through Zubenelhakrabi (γ) and θ to
// 48 Librae, and from σ one runs down through υ to τ.
#let libra-stars = (
  alpha: (14, 50, 53, -16.04, 2.75),
  beta: (15, 17, 0, -9.38, 2.61),
  sigma: (15, 4, 4, -25.28, 3.29),
  gamma: (15, 35, 31, -14.79, 3.91),
  theta: (15, 53, 49, -16.73, 4.15),
  lib48: (15, 58, 11, -14.28, 4.88),
  upsilon: (15, 37, 1, -28.14, 3.58),
  tau: (15, 38, 40, -29.78, 3.66),
  iota: (15, 12, 13, -19.79, 4.54),
  delta: (15, 0, 58, -8.52, 4.92),
)
#let libra-lines = (
  ("beta", "alpha"), ("alpha", "sigma"), ("sigma", "beta"),
  ("beta", "gamma"), ("gamma", "theta"), ("theta", "lib48"),
  ("sigma", "upsilon"), ("upsilon", "tau"),
)

// Each star as a point on the band, in millimetres: east to the left and north up, as in the sky,
// scaled to fit the box at (x, y) of size w by h and centred in it.
#let chart(x, y, w, h) = {
  let dec0 = -19.5
  let raw = libra-stars.pairs().map(((k, (rh, rm, rs, dec, mag))) => {
    let ra = rh + rm / 60 + rs / 3600
    (key: k, x: -ra * 15 * calc.cos(dec0 * 1deg), y: -dec, mag: mag)
  })
  let (x-min, x-max) = (calc.min(..raw.map(s => s.x)), calc.max(..raw.map(s => s.x)))
  let (y-min, y-max) = (calc.min(..raw.map(s => s.y)), calc.max(..raw.map(s => s.y)))
  let k = calc.min(w / (x-max - x-min), h / (y-max - y-min))
  let (ox, oy) = (x + (w - k * (x-max - x-min)) / 2, y + (h - k * (y-max - y-min)) / 2)
  raw.map(s => (s.key, s + (x: ox + k * (s.x - x-min), y: oy + k * (s.y - y-min)))).to-dict()
}

// A star by its magnitude: a soft glow, a core, and for the brighter ones the four long and four
// short rays of the Vela mark.
#let star-radius(mag) = 0.42 * (5.2 - mag) + 0.25
#let rays(r, w, alpha) = polygon(
  fill: white.transparentize(100% - alpha),
  (0mm, -r), (w, -w), (r, 0mm), (w, w), (0mm, r), (-w, w), (-r, 0mm), (-w, -w),
)
#let star-mark(mag, scale: 1) = {
  let r = star-radius(mag) * scale
  let glow = r * 3.4
  place(dx: -glow * 1mm, dy: -glow * 1mm, circle(radius: glow * 1mm, fill: gradient.radial(white.transparentize(62%), white.transparentize(100%))))
  if mag < 3.4 {
    place(rays(r * 3.2mm, r * 0.2mm, 85%))
    place(rotate(45deg, origin: top + left, rays(r * 1.5mm, r * 0.16mm, 70%)))
  }
  place(dx: -r * 0.5mm, dy: -r * 0.5mm, circle(radius: r * 0.5mm, fill: white))
}

// Faint field stars from a fixed linear congruential sequence, so every build draws them alike. A
// star behind text reads as a stray dot, so none falls in the areas given, each (x, y, w, h) in
// millimetres on a band of w by h millimetres.
#let field-stars(w, h, keep-out: (), count: 110, seed: 20261221) = {
  let s = seed
  for _ in range(count) {
    let draws = ()
    for _ in range(4) {
      s = calc.rem(s * 1103515245 + 12345, 2147483648)
      draws.push(s / 2147483648)
    }
    let (fx, fy, fr, fa) = draws
    let (x, y) = (fx * w, fy * h)
    if keep-out.any(((kx, ky, kw, kh)) => x > kx and x < kx + kw and y > ky and y < ky + kh) { continue }
    let r = 0.12 + fr * fr * 0.38
    place(dx: (x - r) * 1mm, dy: (y - r) * 1mm, circle(radius: r * 1mm, fill: white.transparentize(100% - (10% + fa * 38%))))
  }
}

// Positions on the cover in millimetres, each area as (x, y, width, height).
#let sky-height = 150
#let figure-area = (116, 15, 82, 120)
#let star-scale = 1.45
#let cover-background = pdf.artifact(box(
  width: 210mm,
  height: sky-height * 1mm,
  fill: gradient.linear((rgb("#1A0749"), 0%), (rgb("#33108A"), 50%), (rgb("#5B24CC"), 100%), angle: 75deg),
  {
    let stars = chart(..figure-area)
    let (cx, cy) = ((stars.beta.x + stars.sigma.x) / 2, (stars.beta.y + stars.sigma.y) / 2)
    place(top + left, box(width: 100%, height: 100%, fill: gradient.radial(
      rgb("#A78BFA").transparentize(62%),
      rgb("#A78BFA").transparentize(100%),
      center: (cx / 210 * 100%, cy / sky-height * 100%),
      radius: 55%,
    )))
    // None behind the wordmark or the title.
    place(top + left, field-stars(210, sky-height, count: 140, keep-out: ((16, 14, 58, 18), (16, 88, 112, 50))))
    // The lines stop short of each star, as on a star chart, and a short line keeps at least
    // two fifths of its length.
    for (a, b) in libra-lines {
      let (p, q) = (stars.at(a), stars.at(b))
      let (dx, dy) = (q.x - p.x, q.y - p.y)
      let d = calc.sqrt(dx * dx + dy * dy)
      let gap(s) = calc.min(star-radius(s.mag) * star-scale * 2.2, d * 0.3) / d
      let (gp, gq) = (gap(p), gap(q))
      place(top + left, line(
        start: ((p.x + dx * gp) * 1mm, (p.y + dy * gp) * 1mm),
        end: ((q.x - dx * gq) * 1mm, (q.y - dy * gq) * 1mm),
        stroke: 0.8pt + white.transparentize(52%),
      ))
    }
    for s in stars.values() {
      place(top + left, dx: s.x * 1mm, dy: s.y * 1mm, star-mark(s.mag, scale: star-scale))
    }
  },
))

#let running-header = context {
  let pg = here().page()
  let on-page = query(heading.where(level: 1)).filter(h => h.location().page() == pg)
  let before = query(heading.where(level: 1).before(here()))
  let current = if on-page.len() > 0 { on-page.first() } else if before.len() > 0 { before.last() } else { none }
  set text(size: 8pt, fill: muted, weight: "medium")
  block(width: 100%, stroke: (bottom: 0.5pt + hairline), inset: (bottom: 6pt), grid(
    columns: (auto, auto, 1fr, auto),
    column-gutter: 6pt,
    align: (left + horizon, left + horizon, left + horizon, right + horizon),
    vela(4.2mm),
    wordmark(10pt, brand-deep),
    [#h(2pt)#text(fill: hairline)[|]#h(8pt)Broker support matrix],
    if current != none { current.body },
  ))
}

#let running-footer = context {
  set text(size: 8pt, fill: muted, weight: "medium", number-width: "tabular")
  grid(
    columns: (1fr, auto),
    [#report-date#if commit != "" [#h(0.5em)#text(fill: hairline)[|]#h(0.5em)#mono(commit.slice(0, 12))]],
    [Page #counter(page).display() of #counter(page).final().first()],
  )
}

// --- Document -------------------------------------------------------------------------------------------

#set document(title: "Broker support matrix of Libra " + version, author: "Vela Tools")
#set text(font: body-font, size: 9.5pt, fill: ink, lang: "en", region: "gb")
#set par(leading: 0.7em, spacing: 1.2em)
// A line never breaks inside these names.
#show regex("\b(NGSI|JSON|Orion)-(LD)\b"): box
#set table(stroke: (bottom: 0.5pt + hairline, rest: none))
#show table: set text(size: table-text)
#show link: it => if type(it.dest) == str { text(fill: brand, it) } else { it }

#show heading: set text(weight: "bold", fill: brand-deep)
#show heading.where(level: 1): set text(size: 16pt)
#show heading.where(level: 1): set block(above: 28pt, below: 14pt)
#show heading.where(level: 2): set text(size: 12pt)
#show heading.where(level: 2): set block(above: 22pt, below: 9pt)
// A rule in the brand purple closes a level-1 heading.
#show heading.where(level: 1): it => block(sticky: true, width: 100%, stack(it.body, 9pt, line(length: 100%, stroke: 0.8pt + brand)))

#set page(
  paper: "a4",
  margin: (x: 20mm, top: 26mm, bottom: 22mm),
  header: running-header,
  footer: running-footer,
)

#page(margin: 0pt, header: none, footer: none, background: place(top + left, cover-background))[
  // The band: the wordmark at the top, the eyebrow and the title at its foot.
  #place(top + left, box(width: 210mm, height: sky-height * 1mm, inset: (x: 20mm, top: 20mm, bottom: 14mm))[
    #wordmark(24pt, white)
    #v(1fr)
    // The version keeps its own case, in mono, after the upper-case label.
    #text(size: 7.8pt, weight: "medium", fill: lavender, tracking: 0.08em)[INTEGRATION SUITE]#h(0.7em)#text(size: 7.8pt, fill: lavender.transparentize(40%))[·]#h(0.7em)#mono(version, size: 8.6pt, fill: white)
    #v(5.5mm)
    #show title: set text(size: 40pt, weight: "bold", fill: white, tracking: -0.012em)
    #show title: set par(leading: 0.34em)
    #show title: set block(above: 0pt, below: 0pt)
    // Each line moves left by the side bearing of its first letter, so the letters line up with
    // the label above rather than the boxes they stand in.
    #title[#h(-0.055em)Broker support \ #h(-0.045em)matrix]
  ])
  // Below it, the release details and the broker cards, spread over the rest of the page.
  #block(width: 100%, height: 100%, inset: (x: 20mm, top: (sky-height + 13) * 1mm, bottom: 18mm))[
    #form(
      ("tag-outline", [Release], text(weight: "medium", version)),
      ("branch-up-outline", [Commit], if commit == "" [—] else { link(commit-url, mono(commit.slice(0, 12))) }),
      ("calendar-outline", [Date], report-date),
      ("link-outline", [Workflow run], if run-url == none [—] else { link(run-url, mono(run-id)) }),
      ("flask-outline", [Tests], [#test-count tests in #groups.len() groups, run against #brokers.len() brokers]),
      ("layers-outline", [Document], mono(doc-id)),
    )
    #v(1fr)
    #grid(
      columns: (1fr,) * brokers.len(),
      column-gutter: 7mm,
      ..brokers.map(broker-card),
    )
  ]
]

= Summary

Each broker ran the #test-count tests of the integration suite and the broker parity harness, with Libra in front of it. A cell counts the group's departures, worst first, and shows the supported mark where there are none.

// The key, one line in the size of the table, above it.
#block(below: 8pt, {
  set text(size: 7.8pt, fill: muted)
  let items = statuses.keys().map(s => box[#mark(s, size: 1.15em)#h(3pt)#statuses.at(s).label])
  [#eyebrow[Key]#h(10pt)#items.join(h(11pt))]
})

// The broker columns share one width, that of the widest cell, so no cell wraps and the columns
// line up.
#context {
  let rows = ()
  let widest = 0pt
  let cell-inset = 6pt
  for g in groups {
    rows.push(g.name)
    rows.push(text(fill: muted, str(g.tests.len())))
    for b in brokers {
      let rs = g.tests.map(t => result(b, t))
      let w = worst(rs)
      let fill = if w == none or w == "supported" { none } else { statuses.at(w).tint }
      widest = calc.max(widest, measure(text(size: table-text, counts(rs))).width)
      rows.push(table.cell(fill: fill, counts(rs)))
    }
  }
  for b in brokers {
    widest = calc.max(widest, measure(text(size: table-text, counts(b.records))).width)
  }
  table(
    columns: (1fr, auto) + (calc.max(widest + 2 * cell-inset, 22mm),) * brokers.len(),
    inset: (x: 6pt, y: 3.5pt),
    align: (left + horizon, right + horizon) + (left + horizon,) * brokers.len(),
    table.header(th[Group], th(al: right)[Tests], ..brokers.map(broker-head)),
    ..rows,
    table.hline(stroke: 0.8pt + muted),
    text(size: 7.4pt, weight: "bold", fill: brand-deep, tracking: 0.07em, upper[All]),
    text(weight: "bold", str(test-count)),
    ..brokers.map(b => counts(b.records)),
  )
}

#pagebreak(weak: true)
= Departures by broker

Every result other than supported, with what the test recorded about the broker. A note whose status is not the test's own carries its status, so a failing test still shows what it had found.

#let entry-table(b) = {
  let rows = ()
  let first = true
  for g in groups {
    let rs = g.tests.map(t => result(b, t)).filter(r => r.status != "supported")
    if rs.len() == 0 { continue }
    rows.push(group-row(g.name, 3, first: first))
    first = false
    for r in rs {
      let notes = if r.notes.len() == 0 { [The test failed and recorded nothing about the broker.] } else {
        r.notes.map(n => if n.status == r.status { rich(n.reason) } else [#text(weight: "medium", fill: statuses.at(n.status).ink, statuses.at(n.status).label): #rich(n.reason)]).join(parbreak())
      }
      rows += (
        [#test-cell(r.test)#entry-label(b, r.test)],
        box[#on-cap-flat(icon(statuses.at(r.status).icon, fill: statuses.at(r.status).ink, size: 1.15em, alt: statuses.at(r.status).label))#h(4pt)#text(fill: statuses.at(r.status).ink, statuses.at(r.status).label)],
        notes,
      )
    }
  }
  table(
    columns: (1fr, auto, 1fr),
    inset: (x: 5pt, y: 6pt),
    align: left + top,
    table.header(th[Test], th[Status], th[What the test recorded]),
    ..rows,
  )
}

// A section for every broker, in the harness's order. A broker without departures shows a panel in
// the tint of supported, as wide as a table, in place of the table.
#let all-supported(b) = block(
  width: 100%,
  fill: statuses.supported.tint,
  radius: 3pt,
  inset: (x: 10pt, y: 9pt),
  breakable: false,
)[#mark("supported")#h(6pt)#text(weight: "medium", fill: statuses.supported.ink)[No departures]#h(6pt)#text(fill: muted)[All #b.records.len() tests supported.]]

#for b in brokers {
  let ds = departures(b.records)
  heading(level: 2)[#deco("server-outline", fill: brand, size: 1em)#h(5pt)#b.title#h(6pt)#text(size: 9.5pt, weight: "regular", fill: muted, mono(b.version))]
  if ds.len() == 0 {
    all-supported(b)
  } else {
    par[#ds.len() of #b.records.len() tests depart: #statuses.keys().slice(1).filter(s => tally(ds, s) > 0).map(s => [#tally(ds, s) #statuses.at(s).label]).join([, ], last: [ and ]).]
    entry-table(b)
  }
}

#pagebreak(weak: true)
= All results

Every test against every broker, by group. A status other than supported links to its entry under Departures by broker.

// The broker columns are as wide as the widest label, so the test names keep the rest.
#context {
  let label-width = calc.max(..brokers.map(b => measure(text(size: 7pt, weight: "medium", tracking: 0.07em, upper(b.title))).width))
  let rows = ()
  let span = 1 + brokers.len()
  for (k, g) in groups.enumerate() {
    rows.push(group-row(g.name, span, first: k == 0))
    for t in g.tests {
      rows.push(test-cell(t))
      for b in brokers {
        let r = result(b, t)
        rows.push(if r.status == "supported" { mark("supported") } else {
          link(entry-label(b, t), mark(r.status))
        })
      }
    }
  }
  table(
    columns: (1fr,) + (label-width + 7pt,) * brokers.len(),
    inset: (column, _) => (x: if column == 0 { 5pt } else { 3pt }, y: 3.6pt),
    align: (left + horizon,) + (left + horizon,) * brokers.len(),
    table.header(th[Test], ..brokers.map(b => broker-head(b, pad: 3pt))),
    ..rows,
  )
}

#pagebreak(weak: true)
= About this report

CI runs the integration suite and the broker parity harness once against each broker, each in its own job, with Libra in front of a stack that pins the broker's image by digest. This report sets those runs side by side for Libra #box(version), and names in each column the broker version its statuses were observed on.

== Statuses

Each test belongs to a group, the feature it exercises, and records one of six statuses against each broker.

#table(
  columns: (auto, 1fr),
  inset: (x: 5pt, y: 6pt),
  align: left + top,
  table.header(th[Status], th[Meaning]),
  ..statuses.pairs().map(((s, st)) => (
    box[#on-cap-flat(icon(st.icon, fill: st.ink, size: 1.15em, alt: st.label))#h(5pt)#text(fill: st.ink, st.label)],
    st.meaning,
  )).flatten(),
)

A test that passes without recording anything is supported, and a test that fails is failing, whatever it recorded before. Every other status is recorded by the test with its reason, which names that broker's answer. Only a failing test fails the run.

== Test names

A test is shown as the sentence its name spells: #mono[an_entity_inside_the_allowed_scope_is_readable] reads #emph[An entity inside the allowed scope is readable]. No two tests share a name, so the name finds the test in the repository.

== Provenance

#form(
  ("tag-outline", [Release], version),
  ("branch-up-outline", [Commit], if commit == "" [—] else { link(commit-url, mono(commit)) }),
  ("calendar-outline", [Date], report-date),
  ("link-outline", [Workflow run], if run-url == none [—] else { link(run-url, mono(run-url.slice(8))) }),
  ("flask-outline", [Tests], [#test-count tests in #groups.len() groups]),
  ("server-outline", [Brokers], brokers.map(b => [#b.title #mono(b.version)]).join[, ]),
  ("layers-outline", [Document], mono(doc-id)),
)

The release workflow of #link(github, mono(repository)) builds this report from the same support reports as the matrix on the run's summary page. It is dated by its commit, so two builds of one commit from the same reports give the same file.

#v(1fr)
#block(stroke: (top: 0.5pt + hairline), inset: (top: 8pt), width: 100%, text(size: 7.6pt, fill: muted)[
  Set in Roboto and Audiowide, the type of the Libra documentation, with Iosevka for code, all under the SIL Open Font License 1.1. Icons from Reicon, under the MIT License.
])
