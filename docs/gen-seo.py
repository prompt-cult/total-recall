#!/usr/bin/env python3
"""Generate SEO/discovery artifacts into the built mdBook output.

Run after `mdbook build` with the repository root as the working directory.
Writes into `_book/`:

- `llms.txt`  — the llms.txt discovery file for LLM crawlers.
- `robots.txt` — allow-all crawl policy pointing at the sitemap.
- `sitemap.xml` — every book page as an absolute URL.
- `plain.txt`  — the whole book as one plain-text file (single-file view).

The generator is deliberately dependency-free: stdlib only, so the Pages
workflow can run it with the runner's system Python.
"""

import html.parser
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
BOOK = ROOT / "_book"
SRC = ROOT / "docs" / "src"
SITE = "https://prompt-cult.github.io/total-recall"

# Pages mdBook should not expose in the sitemap or reader-facing listings.
EXCLUDE = {"print.html", "searchindex.js", "print"}


def read(title: str) -> str:
    return (SRC / title).read_text(encoding="utf-8")


def first_text(md: str) -> str:
    """First paragraph of a page, markdown syntax stripped."""
    lines = md.splitlines()
    # Drop the leading H1.
    body = []
    started = False
    for line in lines:
        if line.startswith("# "):
            started = True
            continue
        if started:
            body.append(line)
    text = "\n".join(body).strip()
    text = re.sub(r"\[([^\]]+)\]\([^)]+\)", r"\1", text)
    text = re.sub(r"[*_`>#]", "", text)
    text = re.sub(r"[ \t]+", " ", text)
    text = re.sub(r"\s*\n\s*", " ", text)
    paragraphs = [p.strip() for p in text.split("\n\n") if p.strip()]
    return paragraphs[0] if paragraphs else ""


def chapters() -> list[tuple[str, str]]:
    """(title, relative md path) from SUMMARY.md."""
    summary = read("SUMMARY.md")
    out = []
    for line in summary.splitlines():
        m = re.match(r"\s*-\s+\[([^\]]+)\]\(([^)]+\.md)\)", line)
        if m:
            out.append((m.group(1), m.group(2)))
    return out


def page_url(md_path: str) -> str:
    html = md_path.removesuffix(".md") + ".html"
    return f"{SITE}/{html}"


def write_llms(chapters: list[tuple[str, str]]) -> None:
    description = first_text(read("index.md")) or "Session memory mining for coding agents."
    lines = [
        "# total-recall",
        "",
        f"> {description}",
        "",
        SITE,
        "",
    ]
    lines.append("## Documentation")
    lines.append("")
    for title, md in chapters:
        lines.append(f"- [{title}]({page_url(md)}): {first_text(read(md))}")
        lines.append("")
    (BOOK / "llms.txt").write_text("\n".join(lines).rstrip() + "\n", encoding="utf-8")


def write_robots() -> None:
    (BOOK / "robots.txt").write_text(
        "User-agent: *\nAllow: /\n"
        f"Sitemap: {SITE}/sitemap.xml\n",
        encoding="utf-8",
    )


def write_sitemap(chapters: list[tuple[str, str]]) -> None:
    urls: list[str] = []
    for url in [f"{SITE}/index.html"] + [page_url(md) for _, md in chapters]:
        if url not in urls:
            urls.append(url)
    lines = [
        '<?xml version="1.0" encoding="UTF-8"?>',
        '<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">',
    ]
    for url in urls:
        lines.append(f"  <url><loc>{url}</loc></url>")
    lines.append("</urlset>")
    (BOOK / "sitemap.xml").write_text("\n".join(lines) + "\n", encoding="utf-8")


class TextExtractor(html.parser.HTMLParser):
    """Visible text of the book's <main> content, headings separated."""

    SKIP = {"script", "style", "svg"}
    HEADINGS = {"h1", "h2", "h3", "h4", "h5", "h6"}

    def __init__(self) -> None:
        super().__init__(convert_charrefs=True)
        self.parts: list[str] = []
        self.main_depth = 0
        self.skip_depth = 0
        self._in_heading = False

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        if tag == "main":
            self.main_depth += 1
        elif self.main_depth and tag in self.SKIP:
            self.skip_depth += 1
        elif self.main_depth and tag in self.HEADINGS:
            self._in_heading = True
            self.parts.append("\n\n")

    def handle_endtag(self, tag: str) -> None:
        if tag == "main":
            self.main_depth = max(0, self.main_depth - 1)
        elif self.main_depth and tag in self.SKIP and self.skip_depth:
            self.skip_depth -= 1
        elif self.main_depth and tag in self.HEADINGS:
            self._in_heading = False
            self.parts.append("\n")

    def handle_data(self, data: str) -> None:
        if not self.main_depth or self.skip_depth:
            return
        if self._in_heading:
            self.parts.append(data.strip() + "\n")
        else:
            self.parts.append(data)


def write_plain() -> None:
    print_html = BOOK / "print.html"
    if not print_html.exists():
        print("warning: print.html missing; skipping plain.txt", file=sys.stderr)
        return
    parser = TextExtractor()
    parser.feed(print_html.read_text(encoding="utf-8"))
    text = "".join(parser.parts)
    text = re.sub(r"[ \t]+", " ", text)
    text = re.sub(r"\n{3,}", "\n\n", text).strip()
    (BOOK / "plain.txt").write_text(text + "\n", encoding="utf-8")


HEAD_SNIPPET = f"""<link rel="canonical" href="{SITE}/">
<meta name="description" content="Query the session history your coding agents already store: an MCP server and CLI for Mistral Vibe, OpenCode, Codex, and Pi.">
<meta property="og:site_name" content="total-recall">
<meta property="og:title" content="total-recall — session memory mining">
<meta property="og:description" content="Query the session history your coding agents already store: an MCP server and CLI for Mistral Vibe, OpenCode, Codex, and Pi.">
<meta property="og:type" content="website">
<meta property="og:url" content="{SITE}/">
"""


def inject_head() -> None:
    """Add canonical/OG meta after <head> on every built page."""
    for page in BOOK.rglob("*.html"):
        if page.name in EXCLUDE:
            continue
        html_text = page.read_text(encoding="utf-8")
        if "rel=\"canonical\"" in html_text:
            continue
        if "<head>" not in html_text:
            continue
        page.write_text(html_text.replace("<head>", "<head>\n" + HEAD_SNIPPET, 1), encoding="utf-8")


def main() -> int:
    if not BOOK.exists():
        print("error: _book/ not found; run `mdbook build` first", file=sys.stderr)
        return 1
    items = chapters()
    write_llms(items)
    write_robots()
    write_sitemap(items)
    write_plain()
    inject_head()
    for name in ("llms.txt", "robots.txt", "sitemap.xml", "plain.txt", "head injection"):
        print(f"generated _book/{name}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
