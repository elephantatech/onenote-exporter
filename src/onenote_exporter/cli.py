"""CLI entry point for the OneNote → Logseq exporter."""

from __future__ import annotations

import json
from pathlib import Path

import click
from rich.console import Console
from rich.progress import Progress, SpinnerColumn, TextColumn, BarColumn, TaskProgressColumn
from rich.table import Table

from .auth import get_token, clear_token_cache
from .onenote import OneNoteClient
from .converter import html_to_markdown
from .logseq import write_logseq_page, write_logseq_graph_config
from .analyzer import analyze_heuristic, analyze_with_claude, AnalysisResult

console = Console()

DEFAULT_LOGSEQ_DIR = Path("output/logseq")
DEFAULT_PUBLIC_DIR = Path("output/public")


@click.group()
def main():
    """Export OneNote notebooks to Logseq Markdown and identify public-worthy notes."""
    pass


@main.command()
@click.option("--logseq-dir", default=str(DEFAULT_LOGSEQ_DIR), help="Output dir for Logseq graph")
@click.option("--public-dir", default=str(DEFAULT_PUBLIC_DIR), help="Output dir for public-worthy notes")
@click.option("--use-claude-ai", is_flag=True, help="Use Claude AI to analyze notes (requires ANTHROPIC_API_KEY)")
@click.option("--notebook", default=None, help="Only export this notebook (by name)")
@click.option("--dry-run", is_flag=True, help="Fetch and analyze but don't write files")
@click.option("--public-only", is_flag=True, help="Skip Logseq export, only write public notes")
def export(logseq_dir, public_dir, use_claude_ai, notebook, dry_run, public_only):
    """Export all OneNote pages to Logseq Markdown."""
    logseq_path = Path(logseq_dir)
    public_path = Path(public_dir)

    console.print("[bold]OneNote → Logseq Exporter[/bold]\n")

    # Authenticate
    token = get_token(console)
    client = OneNoteClient(token)

    # Optionally list notebooks to filter
    if notebook:
        notebooks = client.get_notebooks()
        match = next((n for n in notebooks if n.name.lower() == notebook.lower()), None)
        if not match:
            names = [n.name for n in notebooks]
            console.print(f"[red]Notebook '{notebook}' not found.[/red] Available: {names}")
            raise SystemExit(1)

    # Set up output dirs
    if not dry_run:
        if not public_only:
            write_logseq_graph_config(logseq_path)
        public_path.mkdir(parents=True, exist_ok=True)

    public_results: list[AnalysisResult] = []
    total_pages = 0
    public_count = 0

    analyze_fn = analyze_with_claude if use_claude_ai else analyze_heuristic

    with Progress(
        SpinnerColumn(),
        TextColumn("[progress.description]{task.description}"),
        BarColumn(),
        TaskProgressColumn(),
        console=console,
    ) as progress:
        task = progress.add_task("Exporting pages...", total=None)

        for page in client.iter_all_pages():
            # Filter by notebook if requested
            if notebook and page.notebook_name.lower() != notebook.lower():
                continue

            total_pages += 1
            progress.update(
                task,
                description=f"[cyan]{page.notebook_name}[/cyan] / {page.section_name} / {page.title[:40]}",
            )

            md = html_to_markdown(page.html)

            if not dry_run and not public_only:
                write_logseq_page(page, md, logseq_path)

            result = analyze_fn(page, md)
            if result.is_public_worthy:
                public_count += 1
                public_results.append(result)
                if not dry_run:
                    _write_public_note(result, md, public_path)

    console.print(f"\n[green]✓ Exported {total_pages} pages[/green]")
    console.print(f"[yellow]★ {public_count} notes flagged as public-worthy[/yellow]\n")

    if not public_only:
        console.print(f"Logseq graph → [bold]{logseq_path.resolve()}[/bold]")
        console.print("  Open Logseq → Add Graph → select that folder\n")

    if public_count > 0:
        _print_public_summary(public_results)
        console.print(f"\nPublic notes → [bold]{public_path.resolve()}[/bold]")
        _write_public_index(public_results, public_path)

    if dry_run:
        console.print("\n[dim](dry run — no files written)[/dim]")


def _write_public_note(result: AnalysisResult, md: str, public_path: Path) -> None:
    """Write a public-worthy note with clean frontmatter."""
    from .logseq import slugify

    page = result.page
    category_dir = public_path / result.suggested_category
    category_dir.mkdir(parents=True, exist_ok=True)

    slug = slugify(page.title)
    created = page.created[:10] if page.created else ""

    frontmatter = (
        f"---\n"
        f"title: \"{page.title}\"\n"
        f"category: {result.suggested_category}\n"
        f"source: onenote\n"
        f"notebook: {page.notebook_name}\n"
        f"section: {page.section_name}\n"
        f"created: {created}\n"
        f"public_confidence: {result.confidence:.2f}\n"
        f"---\n\n"
    )

    file_path = category_dir / f"{slug}.md"
    file_path.write_text(frontmatter + md, encoding="utf-8")


def _write_public_index(results: list[AnalysisResult], public_path: Path) -> None:
    """Write a README index of all public-worthy notes."""
    by_category: dict[str, list[AnalysisResult]] = {}
    for r in results:
        by_category.setdefault(r.suggested_category, []).append(r)

    lines = ["# Public Knowledge Base\n", "_Exported from OneNote — notes worth sharing._\n"]
    for cat, items in sorted(by_category.items()):
        lines.append(f"\n## {cat.title()}\n")
        for item in sorted(items, key=lambda x: x.confidence, reverse=True):
            from .logseq import slugify
            slug = slugify(item.page.title)
            lines.append(f"- [{item.page.title}]({cat}/{slug}.md) — {item.reason}")

    (public_path / "README.md").write_text("\n".join(lines), encoding="utf-8")


def _print_public_summary(results: list[AnalysisResult]) -> None:
    table = Table(title="Public-Worthy Notes", show_header=True, header_style="bold cyan")
    table.add_column("Title", style="bold", max_width=40)
    table.add_column("Notebook", max_width=20)
    table.add_column("Category", style="yellow")
    table.add_column("Confidence", justify="right")
    table.add_column("Reason", max_width=40)

    for r in sorted(results, key=lambda x: x.confidence, reverse=True):
        table.add_row(
            r.page.title[:40],
            r.page.notebook_name[:20],
            r.suggested_category,
            f"{r.confidence:.0%}",
            r.reason[:40],
        )

    console.print(table)


@main.command()
def notebooks():
    """List all OneNote notebooks in your account."""
    token = get_token(console)
    client = OneNoteClient(token)
    nbs = client.get_notebooks()

    table = Table(title="Your OneNote Notebooks")
    table.add_column("Name", style="bold")
    table.add_column("ID", style="dim")

    for nb in nbs:
        table.add_row(nb.name, nb.id)
        for section in client.get_sections(nb.id, nb.name):
            table.add_row(f"  └─ {section.name}", section.id)

    console.print(table)


@main.command()
def logout():
    """Clear the saved Microsoft authentication token."""
    clear_token_cache()
    console.print("[green]Token cache cleared.[/green]")
