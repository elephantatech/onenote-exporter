"""Microsoft Graph API client for OneNote data."""

from __future__ import annotations

import time
from dataclasses import dataclass, field
from typing import Generator

import requests

GRAPH_BASE = "https://graph.microsoft.com/v1.0"


@dataclass
class Page:
    id: str
    title: str
    created: str
    modified: str
    section_id: str
    section_name: str
    notebook_name: str
    content_url: str
    html: str = ""


@dataclass
class Section:
    id: str
    name: str
    notebook_name: str
    pages: list[Page] = field(default_factory=list)


@dataclass
class Notebook:
    id: str
    name: str
    sections: list[Section] = field(default_factory=list)


class OneNoteClient:
    def __init__(self, access_token: str):
        self._headers = {
            "Authorization": f"Bearer {access_token}",
            "Accept": "application/json",
        }

    def _get(self, url: str, params: dict | None = None) -> dict:
        resp = requests.get(url, headers=self._headers, params=params, timeout=30)
        if resp.status_code == 429:
            retry_after = int(resp.headers.get("Retry-After", "10"))
            time.sleep(retry_after)
            return self._get(url, params)
        resp.raise_for_status()
        return resp.json()

    def _get_all(self, url: str) -> list[dict]:
        """Follow @odata.nextLink pagination."""
        items = []
        while url:
            data = self._get(url)
            items.extend(data.get("value", []))
            url = data.get("@odata.nextLink")
        return items

    def get_notebooks(self) -> list[Notebook]:
        raw = self._get_all(f"{GRAPH_BASE}/me/onenote/notebooks")
        return [Notebook(id=n["id"], name=n["displayName"]) for n in raw]

    def get_sections(self, notebook_id: str, notebook_name: str) -> list[Section]:
        raw = self._get_all(
            f"{GRAPH_BASE}/me/onenote/notebooks/{notebook_id}/sections"
        )
        return [
            Section(id=s["id"], name=s["displayName"], notebook_name=notebook_name)
            for s in raw
        ]

    def get_pages(self, section: Section) -> list[Page]:
        raw = self._get_all(
            f"{GRAPH_BASE}/me/onenote/sections/{section.id}/pages",
            params={"$select": "id,title,createdDateTime,lastModifiedDateTime,contentUrl"},
        )
        pages = []
        for p in raw:
            pages.append(
                Page(
                    id=p["id"],
                    title=p.get("title") or "Untitled",
                    created=p.get("createdDateTime", ""),
                    modified=p.get("lastModifiedDateTime", ""),
                    section_id=section.id,
                    section_name=section.name,
                    notebook_name=section.notebook_name,
                    content_url=p["contentUrl"],
                )
            )
        return pages

    def get_page_html(self, page: Page) -> str:
        resp = requests.get(
            page.content_url,
            headers=self._headers,
            timeout=60,
        )
        if resp.status_code == 429:
            retry_after = int(resp.headers.get("Retry-After", "10"))
            time.sleep(retry_after)
            return self.get_page_html(page)
        resp.raise_for_status()
        return resp.text

    def iter_all_pages(self) -> Generator[Page, None, None]:
        """Yield every page across all notebooks."""
        for notebook in self.get_notebooks():
            for section in self.get_sections(notebook.id, notebook.name):
                for page in self.get_pages(section):
                    page.html = self.get_page_html(page)
                    yield page
                    # Polite rate limiting
                    time.sleep(0.5)
