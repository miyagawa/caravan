"""Build the generated pages of https://caravan.cpanmin.us.

    python3 site/build.py --reference REF.json --readme README.md --out _site [--base /dev]

REF.json is `caravan generate json`'s output: the command reference, from the same
source as the man pages. README.md gives the guides, compatibility and FAQ pages.
With --base, the pages go under that path (the docs for the master branch, in
/dev). --check DIR checks every internal link and anchor in DIR's pages.

Needs the `markdown` package: `uv run --with markdown python3 site/build.py ...`.
"""

import argparse
import html
import json
import re
import sys
from pathlib import Path

SITE = Path(__file__).resolve().parent
REPO = "https://github.com/miyagawa/caravan"

# The command index's groups, in the README's order. Every command with a page must be
# in exactly one, so a new command fails the build until it has a place here.
GROUPS = [
    ("Projects", ["init", "add", "remove", "install", "list", "update", "diff"]),
    ("Run scripts and commands", ["run", "exec"]),
    ("Inspect dependencies", ["tree", "info", "look"]),
    ("Audit and test dependencies", ["audit", "test-deps"]),
    ("Package for offline installs", ["package"]),
    ("Modules outside a project", ["lib"]),
    ("CPAN commands on your PATH", ["tool"]),
    ("Perls", ["perl"]),
    ("Other", ["version"]),
]

# The README's sections that become pages: (page, title, lead, the H2 sections)
README_PAGES = [
    ("guides", "Guides", "Everyday tasks and advanced setups, each with the commands to run.", ["Everyday tasks", "Advanced topics"]),
    ("compatibility", "Compatibility", "Use Caravan in place of cpanm, cpm, Carton and Carmel, and switch an existing project.", ["Aliases for cpanm, cpm, Carton, and Carmel"]),
    ("faq", "FAQ", "Short answers to common questions about Caravan.", ["FAQ"]),
]

NAV = [("/start", "Getting started"), ("/guides", "Guides"), ("/commands/", "Commands"), ("/compatibility", "Compatibility"), ("/faq", "FAQ")]


def esc(s):
    return html.escape(s, quote=True)


def slug(text):
    """A heading's anchor, as GitHub makes it"""
    s = re.sub(r"<[^>]+>", "", text)
    s = html.unescape(s).strip().lower()
    s = re.sub(r"[^\w\- ]", "", s)
    return s.replace(" ", "-")


def page_url(page, base):
    """caravan-lib-install -> /commands/lib-install; caravan -> /commands/"""
    name = page.removeprefix("caravan").removeprefix("-")
    return f"{base}/commands/{name}" if name else f"{base}/commands/"


def code_block(text):
    # help text lines up in columns, so it scrolls rather than wraps
    return f'<div class="block columns-kept"><div class="scroll"><pre><code>{esc(text)}</code></pre></div></div>'


class Linker:
    """Links man page names (caravan-install(1)) and `man caravan-install` to their pages"""

    def __init__(self, pages, base):
        self.pages = set(pages)
        self.base = base

    def man_refs(self, s):
        def ref(m):
            name = m.group(1)
            return f'<a href="{page_url(name, self.base)}">{m.group(0)}</a>' if name in self.pages else m.group(0)

        return re.sub(r"\b(caravan(?:-[a-z0-9]+)*)\((\d)\)", ref, s)

    def prose(self, s, options=()):
        """Help prose (escaped): man page names and `caravan COMMAND` link to their pages,
        and options are code, linked to their entry when this page lists them"""
        s = self.man_refs(s)

        def command(m):
            words = m.group(1).split()
            for n in range(len(words), 0, -1):
                name = "caravan-" + "-".join(words[:n])
                if name in self.pages:
                    rest = m.group(1)[1 + len(" ".join(words[:n])) :]
                    return f'<a href="{page_url(name, self.base)}"><code>caravan {" ".join(words[:n])}</code></a>{rest}'
            return m.group(0)

        s = re.sub(r"(?<![\w/-])caravan((?: [a-z][a-z-]*[a-z]){1,2})(?![\w(-])", command, s)

        def option(m):
            o = m.group(1)
            return f'<a href="#{o[2:]}"><code>{o}</code></a>' if o[2:] in options else f"<code>{o}</code>"

        return re.sub(r"(?<![\w-])(--[a-z][a-z0-9-]*[a-z0-9])(?![\w-])", option, s)

    def man_code(self, s):
        def ref(m):
            name = m.group(1)
            return f'<a href="{page_url(name, self.base)}"><code>man {name}</code></a>' if name in self.pages else m.group(0)

        return re.sub(r"<code>man (caravan(?:-[a-z0-9]+)*)</code>", ref, s)


def text_html(text, linker, options=()):
    """Help text as HTML: paragraphs reflow, and indented lines (examples, lists) stay as
    written, as the man pages show them"""
    out, para, block = [], [], []

    def flush():
        if para:
            out.append("<p>" + linker.prose(esc(" ".join(para)), options) + "</p>")
            para.clear()
        if block:
            out.append(code_block("\n".join(block)))
            block.clear()

    for line in (text or "").splitlines():
        if line.startswith("  "):
            if para:
                out.append("<p>" + linker.prose(esc(" ".join(para)), options) + "</p>")
                para.clear()
            block.append(line[2:])
        elif not line.strip():
            flush()
        else:
            if block:
                out.append(code_block("\n".join(block)))
                block.clear()
            para.append(line.strip())
    flush()
    return "\n".join(out)


def layout(title, description, current, lead, body, toc, base, heading=None):
    tpl = (SITE / "_layout.html").read_text()
    nav = "\n".join(
        f'      <a href="{"" if href == "/start" else base}{href}"{" aria-current=\"page\"" if href == current else ""}>{label}</a>' for href, label in NAV
    )
    toc_html = ""
    if toc:
        links = []
        for item in toc:
            if item[0] == "label":
                links.append(f'      <p class="label">{esc(item[1])}</p>')
            else:
                # plain text: the sidebar's links are flex boxes, which split code spans apart
                links.append(f'      <a href="#{item[0]}">{re.sub(r"<[^>]+>", "", item[1])}</a>')
        toc_html = '    <nav aria-label="On this page">\n      <p class="label">On this page</p>\n' + "\n".join(links) + "\n    </nav>"
    banner = ""
    if base:
        banner = '<p class="label">Docs for the master branch. For the latest release, see <a href="/">caravan.cpanmin.us</a>.</p>\n        '
    noindex = '\n  <meta name="robots" content="noindex">' if base else ""
    return (
        tpl.replace("{{title}}", esc(title))
        .replace("{{description}}", esc(description))
        .replace("{{noindex}}", noindex)
        .replace("{{nav}}", nav)
        .replace("{{heading}}", heading or esc(title.split(" — ")[0]))
        .replace("{{banner}}", banner)
        .replace("{{lead}}", lead)
        .replace("{{toc_class}}", "" if toc else " single")
        .replace("{{toc}}", toc_html)
        .replace("{{body}}", body)
        .replace("{{base}}", base)
    )


def write(out, rel, text):
    p = out / rel
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(text)


# The command reference


def command_page(c, linker, base):
    sections, toc = [], []

    def section(id_, title, inner):
        toc.append((id_, esc(title)))
        sections.append(f'      <section id="{id_}">\n        <h2>{esc(title)}</h2>\n{inner}\n      </section>')

    usage = c["usage"]
    if c["aliases"]:
        usage += "\n\nAlias: " + ", ".join(f"{' '.join(c['command'].split()[:-1])} {a}" for a in c["aliases"])
    section("usage", "Usage", code_block(usage))
    opts = {o["id"] for o in c["options"]}
    desc = c["description"] or ""
    first, _, rest = desc.partition("\n\n")
    # the description's first line is the lead's sentence again
    if " ".join(first.split()).rstrip(".") == (c["about"] or "").rstrip("."):
        desc = rest
    section("description", "Description", text_html(desc, linker, opts))
    if c["arguments"]:
        items = []
        for a in c["arguments"]:
            id_ = "arg-" + re.sub(r"[^a-z0-9]+", "-", a["name"].lower()).strip("-")
            items.append(f'<dt id="{id_}"><code>{esc(a["name"])}</code></dt>\n<dd>{text_html(a["help"], linker, opts)}{extras(a)}</dd>')
        section("arguments", "Arguments", '<dl class="options">\n' + "\n".join(items) + "\n</dl>")
    if c["options"]:
        items = []
        for o in c["options"]:
            flags = ", ".join(f"<code>{esc(f)}</code>" for f in o["flags"])
            if o["value"]:
                flags += f" <code>{esc(o['value'])}</code>"
            items.append(f'<dt id="{esc(o["id"])}"><a href="#{esc(o["id"])}">{flags}</a></dt>\n<dd>{text_html(o["help"], linker, opts)}{extras(o)}</dd>')
        section("options", "Options", '<dl class="options">\n' + "\n".join(items) + "\n</dl>")
    if c["subcommands"]:
        section("commands", "Commands", command_list(c["subcommands"], c["command"], base))
    if c["examples"]:
        section("examples", "Examples", code_block(dedent(c["examples"])))
    if c["notes"]:
        section("notes", "Notes", text_html(c["notes"], linker, opts))
    see = []
    if c["parent"]:
        see.append(c["parent"] + "(1)")
    see += ["caravan-toml(5)", "caravan-env(7)"]
    section("see-also", "See also", "<p>" + linker.man_refs(", ".join(see)) + f'. In a terminal: <code>man {esc(c["page"])}</code>.</p>')
    lead = "<p class=\"lead\">" + linker.man_refs(esc(c["about"] or "")) + "</p>"
    body = "\n\n".join(sections)
    title = f"{c['command']} — Caravan command reference"
    return layout(title, c["about"] or c["command"], "/commands/", lead, body, toc, base, heading=f"<code>{esc(c['command'])}</code>")


def extras(o):
    return "".join(f'<p class="note">{esc(e)}</p>' for e in o.get("extra", []))


def dedent(text):
    return "\n".join(l[2:] if l.startswith("  ") else l for l in text.splitlines())


def command_list(subs, parent, base):
    rows = []
    for s in subs:
        name = f"{parent} {s['name']}"
        cell = f'<a href="{page_url(s["page"], base)}"><code>{esc(name)}</code></a>' if s["page"] else f"<code>{esc(name)}</code>"
        if s["aliases"]:
            cell += " <span class=\"note\">(" + ", ".join(esc(a) for a in s["aliases"]) + ")</span>"
        rows.append(f"<tr><th>{cell}</th><td>{esc(s['about'] or '')}</td></tr>")
    return '<div class="scroll"><table class="commands"><tbody>\n' + "\n".join(rows) + "\n</tbody></table></div>"


def commands_index(ref, linker, base):
    root = ref["commands"][0]
    by_name = {s["name"]: s for s in root["subcommands"]}
    placed = [n for _, names in GROUPS for n in names]
    missing = sorted(set(n for n, s in by_name.items() if s["page"]) - set(placed))
    unknown = sorted(set(placed) - set(by_name))
    if missing or unknown or len(placed) != len(set(placed)):
        sys.exit(f"site/build.py: GROUPS doesn't match the commands: missing {missing}, unknown {unknown}")
    sections, toc = [], []
    toc.append(("label", "Commands"))
    for title, names in GROUPS:
        id_ = slug(title)
        toc.append((id_, esc(title)))
        sections.append(f'      <section id="{id_}">\n        <h2>{esc(title)}</h2>\n{command_list([by_name[n] for n in names], "caravan", base)}\n      </section>')
    toc.append(("label", "Reference"))
    alias_rows = [{"name": a["name"], "about": a["help"].splitlines()[0].split(" - ", 1)[1], "page": f"caravan-{a['name']}", "aliases": []} for a in ref["aliases"]]
    toc.append(("aliases", "Aliases"))
    sections.append(f'      <section id="aliases">\n        <h2>Aliases</h2>\n        <p>Familiar commands for people coming from cpanm, cpm, Carton and Carmel. See <a href="{base}/compatibility">Compatibility</a>.</p>\n{command_list(alias_rows, "caravan", base)}\n      </section>')
    rows = "\n".join(
        f'<tr><th><a href="{page_url(s["page"], base)}"><code>{esc(s["page"])}({s["section"]})</code></a></th><td>{esc(s["about"])}</td></tr>' for s in ref["settings"]
    )
    toc.append(("settings", "Settings"))
    sections.append(f'      <section id="settings">\n        <h2>Settings</h2>\n<div class="scroll"><table class="commands"><tbody>\n{rows}\n</tbody></table></div>\n      </section>')
    every = sorted((c for c in ref["commands"][1:]), key=lambda c: c["command"])
    items = "\n".join(f'<li><a href="{page_url(c["page"], base)}"><code>{esc(c["command"])}</code></a></li>' for c in every)
    toc.append(("a-z", "All commands, A to Z"))
    sections.append(f'      <section id="a-z">\n        <h2>All commands, A to Z</h2>\n<ul class="az">\n{items}\n</ul>\n      </section>')
    opts = "\n".join(
        f'<dt id="{esc(o["id"])}"><a href="#{esc(o["id"])}">' + ", ".join(f"<code>{esc(f)}</code>" for f in o["flags"]) + (f" <code>{esc(o['value'])}</code>" if o["value"] else "") + f'</a></dt>\n<dd>{text_html(o["help"], linker)}</dd>'
        for o in root["options"]
    )
    toc.append(("global-options", "Global options"))
    sections.append(f'      <section id="global-options">\n        <h2>Global options</h2>\n<dl class="options">\n{opts}\n</dl>\n      </section>')
    lead = f'<p class="lead">Every command of Caravan {esc(ref["version"])}, generated from its built-in help: the same text as <code>caravan COMMAND --help</code> and the man pages.</p>'
    return layout("Command reference — Caravan", "Every Caravan command, with its options and examples.", "/commands/", lead, "\n\n".join(sections), toc, base)


def alias_page(a, linker, base):
    first, rest = a["help"].split("\n", 1)
    about = first.split(" - ", 1)[1]
    lead = f'<p class="lead">{esc(about[0].upper() + about[1:])}.</p>'
    body = f'      <section id="description">\n{text_html(rest.strip(chr(10)), linker)}\n        <p>See <a href="{base}/compatibility">Compatibility</a> for how each tool\'s projects carry over.</p>\n      </section>'
    return layout(f"caravan {a['name']} — Caravan command reference", first, "/commands/", lead, body, [], base, heading=f"<code>caravan {esc(a['name'])}</code>")


def settings_page(s, linker, base):
    items = "\n".join(f'<dt id="{esc(k)}"><a href="#{esc(k)}"><code>{esc(k)}</code></a></dt>\n<dd>{text_html(v, linker)}</dd>' for k, v in s["entries"])
    title = "Environment variables" if s["section"] == "7" else "caravan.toml"
    body = (
        f'      <section id="description">\n{text_html(s["intro"], linker)}\n      </section>\n\n'
        f'      <section id="{"variables" if s["section"] == "7" else "keys"}">\n        <h2>{"Variables" if s["section"] == "7" else "Keys"}</h2>\n<dl class="options">\n{items}\n</dl>\n      </section>'
    )
    lead = f'<p class="lead">{esc(s["about"][0].upper() + s["about"][1:])}. In a terminal: <code>man {esc(s["page"])}</code>.</p>'
    return layout(f"{title} — Caravan command reference", s["about"], "/commands/", lead, body, [], base, heading=esc(title))


# The README pages


def readme_pages(readme, linker, base):
    import markdown

    text = Path(readme).read_text()
    # every heading's anchor, in order, numbered as GitHub numbers repeats
    seen, anchors = {}, []
    for m in re.finditer(r"^(#{1,6}) (.+)$", text, re.M):
        s = slug(markdown.markdown(m.group(2)))
        n = seen.get(s, 0)
        seen[s] = n + 1
        anchors.append((len(m.group(1)), m.group(2), s if n == 0 else f"{s}-{n}"))
    # the H2 sections' markdown, and which page each anchor ends up on
    parts = re.split(r"^(?=## )", text, flags=re.M)
    by_title = {p.splitlines()[0][3:].strip(): p for p in parts if p.startswith("## ")}
    where = {}
    current = None
    whole = set()
    for level, title, a in anchors:
        if level == 2:
            current = next((page for page, _, _, h2s in README_PAGES if title in h2s), None)
            if current and len(next(h for p, _, _, h in README_PAGES if p == current)) == 1:
                whole.add(a)
        if current:
            where[a] = current

    def fix_links(h):
        def href(m):
            url = m.group(1)
            if url.startswith("#"):
                page = where.get(url[1:])
                if page and url[1:] in whole:
                    return f'href="{base}/{page}"'
                return f'href="{base}/{page}{url}"' if page else f'href="{REPO}{url}"'
            if re.match(r"[a-z]+:", url) or url.startswith("/"):
                return m.group(0)
            return f'href="{REPO}/blob/master/{url}"'

        return re.sub(r'href="([^"]*)"', href, h)

    i = 0
    out = {}
    for page, title, lead, h2s in README_PAGES:
        sections, toc = [], []
        for h2 in h2s:
            md = by_title.get(h2)
            if md is None:
                sys.exit(f"site/build.py: README.md has no section '## {h2}'")
            body = md.split("\n", 1)[1]
            # each ### (or #### in the FAQ) starts a section
            level = "###" if re.search(r"^### ", body, re.M) else "####"
            chunks = re.split(rf"^(?={level} )", body, flags=re.M)
            intro = chunks[0].strip()
            if len(h2s) > 1:
                toc.append(("label", h2))
            if intro:
                h = render(intro, linker, fix_links)
                if len(h2s) > 1:
                    a = slug(markdown.markdown(h2))
                    sections.append(f'      <section id="{a}">\n        <h2>{esc(h2)}</h2>\n{h}\n      </section>')
                else:
                    sections.append(f"      <section>\n{h}\n      </section>")
            for chunk in chunks[1:]:
                head, _, rest = chunk.partition("\n")
                head_html = markdown.markdown(head[len(level) + 1 :]).removeprefix("<p>").removesuffix("</p>")
                a = next(x for lv, t, x in anchors if t == head[len(level) + 1 :] and where.get(x) == page)
                toc.append((a, head_html))
                sections.append(f'      <section id="{a}">\n        <h2>{head_html}</h2>\n{render(rest, linker, fix_links)}\n      </section>')
        out[page] = layout(f"{title} — Caravan", lead, f"/{page}", f'<p class="lead">{esc(lead)}</p>', "\n\n".join(sections), toc, base)
        i += 1
    return out


def render(md, linker, fix_links):
    import markdown

    h = markdown.markdown(md, extensions=["tables", "fenced_code"])
    # sub-headings inside a section go down a level, with GitHub's anchors
    h = re.sub(r"<h([3-6])>(.*?)</h\1>", lambda m: f'<h3 id="{slug(m.group(2))}">{m.group(2)}</h3>', h)
    h = re.sub(r"<pre><code[^>]*>(.*?)</code></pre>", lambda m: f'<div class="block"><div class="scroll"><pre><code>{m.group(1)}</code></pre></div></div>', h, flags=re.S)
    h = re.sub(r"(<table>.*?</table>)", r'<div class="scroll">\1</div>', h, flags=re.S)
    h = linker.man_code(h)
    return fix_links(h)


# Link check


def check(root):
    """Every internal href and anchor in root's pages resolves"""
    root = Path(root)
    ids, links = {}, []
    for f in root.rglob("*.html"):
        t = f.read_text()
        rel = "/" + str(f.relative_to(root))
        url = rel.removesuffix("index.html").removesuffix(".html")
        ids[url] = set(re.findall(r'\bid="([^"]+)"', t))
        for h in re.findall(r'href="([^"]+)"', t):
            links.append((url, h))
    bad = []
    for page, h in links:
        if re.match(r"[a-z]+:", h) or h.startswith("//"):
            continue
        path, _, frag = h.partition("#")
        target = page if not path else path
        if target not in ids:
            if not (root / target.lstrip("/")).is_file():
                bad.append(f"{page}: {h} (no page)")
            continue
        if frag and frag not in ids[target]:
            bad.append(f"{page}: {h} (no anchor)")
    for b in bad:
        print(b, file=sys.stderr)
    return not bad


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--reference")
    ap.add_argument("--readme")
    ap.add_argument("--out")
    ap.add_argument("--base", default="")
    ap.add_argument("--check")
    args = ap.parse_args()
    if args.check:
        sys.exit(0 if check(args.check) else 1)
    ref = json.loads(Path(args.reference).read_text())
    out = Path(args.out) / args.base.lstrip("/")
    pages = [c["page"] for c in ref["commands"]] + [f"caravan-{a['name']}" for a in ref["aliases"]] + [s["page"] for s in ref["settings"]]
    linker = Linker(pages, args.base)
    write(out, "commands/index.html", commands_index(ref, linker, args.base))
    for c in ref["commands"][1:]:
        write(out, f"commands/{c['page'].removeprefix('caravan-')}.html", command_page(c, linker, args.base))
    for a in ref["aliases"]:
        write(out, f"commands/{a['name']}.html", alias_page(a, linker, args.base))
    for s in ref["settings"]:
        write(out, f"commands/{s['page'].removeprefix('caravan-')}.html", settings_page(s, linker, args.base))
    for page, text in readme_pages(args.readme, linker, args.base).items():
        write(out, f"{page}.html", text)
    if args.base:
        rows = "\n".join(
            f'<tr><th><a href="{args.base}{href}">{label}</a></th><td>{about}</td></tr>'
            for href, label, about in [
                ("/guides", "Guides", "Everyday tasks and advanced setups"),
                ("/commands/", "Commands", "Every command, with its options and examples"),
                ("/compatibility", "Compatibility", "cpanm, cpm, Carton and Carmel"),
                ("/faq", "FAQ", "Common questions"),
            ]
        )
        body = f'      <section>\n<div class="scroll"><table class="commands"><tbody>\n{rows}\n</tbody></table></div>\n      </section>'
        lead = f'<p class="lead">The docs for Caravan\'s master branch ({esc(ref["version"])} and unreleased changes), built on each push.</p>'
        write(out, "index.html", layout("Docs for the master branch — Caravan", "Caravan's docs for its master branch.", "", lead, body, [], args.base, heading="Master branch docs"))


if __name__ == "__main__":
    main()
