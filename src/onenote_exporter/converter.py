"""Convert OneNote HTML to clean Markdown."""

from __future__ import annotations

import re

import html2text


def html_to_markdown(html: str) -> str:
    """Convert OneNote HTML to clean Markdown text."""
    h = html2text.HTML2Text()
    h.ignore_links = False
    h.ignore_images = False
    h.ignore_tables = False
    h.body_width = 0           # No line wrapping
    h.protect_links = True
    h.wrap_links = False
    h.unicode_snob = True
    h.mark_code = True

    md = h.handle(html)
    md = _clean_markdown(md)
    return md


def _clean_markdown(text: str) -> str:
    # Remove OneNote-specific metadata spans
    text = re.sub(r"\[image\]\(data:image[^)]*\)", "", text)

    # Collapse 3+ blank lines to 2
    text = re.sub(r"\n{3,}", "\n\n", text)

    # Remove trailing whitespace from lines
    text = "\n".join(line.rstrip() for line in text.splitlines())

    # Remove leading blank lines
    text = text.lstrip("\n")

    return text
