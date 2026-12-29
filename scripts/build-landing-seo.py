#!/usr/bin/env python3
"""Generate discovery metadata for the Pages deployment URL."""

import argparse
import json
from html import escape
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import urlsplit
from xml.etree.ElementTree import Element, ElementTree, SubElement, indent


REPOSITORY = "https://github.com/MoonTechnica/orochi"
METADATA_MARKER = "<!-- Search metadata -->"
PAGES = {"en": "index.html", "ja": "ja.html"}


class PageHead(HTMLParser):
    def __init__(self, html):
        super().__init__()
        self.title = ""
        self.description = ""
        self.language = ""
        self.in_title = False
        self.feed(html)

    def handle_starttag(self, tag, attrs):
        self.in_title = tag == "title"
        attributes = dict(attrs)
        if tag == "html":
            self.language = attributes.get("lang", "")
        if tag == "meta" and attributes.get("name") == "description":
            self.description = attributes.get("content", "")

    def handle_endtag(self, tag):
        if tag == "title":
            self.in_title = False

    def handle_data(self, data):
        if self.in_title:
            self.title += data


def render_metadata(language, page, urls):
    home = urls["en"]
    url = urls[language]
    image = f"{home}assets/orochi-workspace{'-en' if language == 'en' else ''}.webp"
    image_alt = "Orochi desktop workspace" if language == "en" else "Orochiのデスクトップ画面"
    metadata = [
        f'<link rel="canonical" href="{escape(url)}">',
        '<meta name="robots" content="max-image-preview:large">',
    ]
    for locale, alternate in {**urls, "x-default": home}.items():
        metadata.append(f'<link rel="alternate" hreflang="{locale}" href="{escape(alternate)}">')
    for prop, value in {
        "og:type": "website",
        "og:site_name": "Orochi",
        "og:locale": "en_US" if language == "en" else "ja_JP",
        "og:locale:alternate": "ja_JP" if language == "en" else "en_US",
        "og:url": url,
        "og:title": page.title,
        "og:description": page.description,
        "og:image": image,
        "og:image:width": "1360",
        "og:image:height": "800",
        "og:image:alt": image_alt,
    }.items():
        metadata.append(f'<meta property="{prop}" content="{escape(value)}">')
    metadata.append('<meta name="twitter:card" content="summary_large_image">')

    application_id = f"{home}#software"
    website_id = f"{home}#website"
    structured_data = {
        "@context": "https://schema.org",
        "@graph": [
            {
                "@type": "WebPage",
                "@id": f"{url}#webpage",
                "url": url,
                "name": page.title,
                "description": page.description,
                "inLanguage": language,
                "isPartOf": {"@id": website_id},
                "mainEntity": {"@id": application_id},
            },
            {
                "@type": "SoftwareApplication",
                "@id": application_id,
                "name": "Orochi",
                "url": home,
                "sameAs": REPOSITORY,
                "description": {"@value": page.description, "@language": language},
                "applicationCategory": "DeveloperApplication",
                "operatingSystem": "macOS, Windows, Linux",
                "license": f"{REPOSITORY}/blob/main/LICENSE",
                "offers": {"@type": "Offer", "url": f"{url}#download", "price": 0},
                "image": f"{home}assets/orochi.png",
                "screenshot": image,
            },
        ],
    }
    if language == "en":
        structured_data["@graph"].append({
            "@type": "WebSite", "@id": website_id, "url": home, "name": "Orochi",
        })
    json_ld = json.dumps(structured_data, ensure_ascii=False, indent=2).replace("<", "\\u003c")
    metadata.append(f'<script type="application/ld+json">\n{json_ld}\n</script>')
    return "\n  ".join(metadata)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base-url", required=True, help="Public HTTPS URL, including any project path")
    parser.add_argument("--site-dir", type=Path, default=Path("site"))
    args = parser.parse_args()
    base = urlsplit(args.base_url)
    if base.scheme != "https" or not base.hostname or base.username or base.query or base.fragment:
        parser.error("--base-url must be a public HTTPS URL with no credentials, query, or fragment")

    site_dir = args.site_dir
    home = args.base_url.rstrip("/") + "/"
    urls = {"en": home, "ja": f"{home}ja.html"}
    pages = {}
    for language, filename in PAGES.items():
        path = site_dir / filename
        html = path.read_text(encoding="utf-8")
        page = PageHead(html)
        if html.count(METADATA_MARKER) != 1 or not page.title.strip() or not page.description:
            parser.error(f"{path} must include a metadata marker, title, and description")
        if page.language != language:
            parser.error(f"{path} html lang must be {language!r}")
        pages[path] = html.replace(METADATA_MARKER, render_metadata(language, page, urls))

    for path, html in pages.items():
        path.write_text(html, encoding="utf-8")

    sitemap = Element("urlset", {"xmlns": "http://www.sitemaps.org/schemas/sitemap/0.9"})
    for url in urls.values():
        SubElement(SubElement(sitemap, "url"), "loc").text = url
    indent(sitemap)
    ElementTree(sitemap).write(site_dir / "sitemap.xml", encoding="UTF-8", xml_declaration=True)

    # A project Pages site uses the shared origin's robots.txt. Only an origin
    # we serve at its root can advertise its sitemap and crawl policy here.
    if not base.path.strip("/"):
        (site_dir / "robots.txt").write_text(
            f"User-agent: *\nAllow: /\n\nSitemap: {home}sitemap.xml\n",
            encoding="utf-8",
        )


if __name__ == "__main__":
    main()
